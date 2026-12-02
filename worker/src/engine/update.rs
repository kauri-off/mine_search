use std::{
    future::Future,
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::{
    sync::{Notify, Semaphore, watch},
    task::JoinSet,
    time::{Instant, sleep_until, timeout},
};
use tokio_stream::{Stream, StreamExt};
use tracing::{debug, error, info};

use super::{Engine, RuntimeConfig, UpdateTargetItem};

const DEFAULT_UPDATE_INTERVAL_SECS: u64 = 600;
const DEFAULT_UPDATE_CONCURRENCY: usize = 50;
const RETRY_INTERVAL_SECS: u64 = 10;
const SEARCH_SETTLE: Duration = Duration::from_secs(20);
const TARGET_STREAM_IDLE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateTrigger {
    Automatic,
    Manual,
}

impl UpdateTrigger {
    fn allowed(self, cfg: &RuntimeConfig) -> bool {
        self == Self::Manual || cfg.update_module
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CycleOutcome {
    Completed,
    NoSession,
    Disabled,
    FetchFailed,
    StreamFailed,
    StreamTimedOut,
    Aborted,
}

async fn park_while_disabled(
    trigger: &Notify,
    cfg_rx: &mut watch::Receiver<RuntimeConfig>,
) -> Option<UpdateTrigger> {
    loop {
        tokio::select! {
            _ = trigger.notified() => return Some(UpdateTrigger::Manual),
            res = cfg_rx.changed() => {
                res.ok()?;
                if cfg_rx.borrow().update_module {
                    return Some(UpdateTrigger::Automatic);
                }
            }
        }
    }
}

fn wait_secs(cfg: &RuntimeConfig, last_outcome: CycleOutcome) -> u64 {
    if matches!(
        last_outcome,
        CycleOutcome::NoSession | CycleOutcome::FetchFailed
    ) {
        RETRY_INTERVAL_SECS
    } else if cfg.update_interval_secs == 0 {
        DEFAULT_UPDATE_INTERVAL_SECS
    } else {
        cfg.update_interval_secs as u64
    }
}

// See docs/adr/0004-worker-control-and-reporting.md#update-targets-and-discovery-filters
async fn wait_for_initial_update(
    engine: &Engine,
    cfg_rx: &mut watch::Receiver<RuntimeConfig>,
) -> Option<UpdateTrigger> {
    let mut ready_rx = engine.targets.ready_client();
    loop {
        let ready = ready_rx.borrow_and_update().is_some();
        let enabled = cfg_rx.borrow_and_update().update_module;
        if ready && enabled {
            return Some(UpdateTrigger::Automatic);
        }
        tokio::select! {
            _ = engine.trigger_update.notified() => return Some(UpdateTrigger::Manual),
            res = ready_rx.changed() => { res.ok()?; }
            res = cfg_rx.changed() => { res.ok()?; }
        }
    }
}

pub(super) async fn update_loop(engine: Arc<Engine>) {
    let mut cfg_rx = engine.cfg_tx.subscribe();
    let mut last_outcome = loop {
        let Some(trigger) = wait_for_initial_update(&engine, &mut cfg_rx).await else {
            return;
        };
        if engine.is_draining() {
            return;
        }
        let outcome = run_update_cycle(&engine, trigger).await;
        if !matches!(outcome, CycleOutcome::NoSession | CycleOutcome::Disabled) {
            break outcome;
        }
    };

    let mut last_end = Instant::now();
    loop {
        let cfg = cfg_rx.borrow_and_update().clone();
        let trigger = if cfg.update_module {
            let due = last_end + Duration::from_secs(wait_secs(&cfg, last_outcome));
            tokio::select! {
                _ = sleep_until(due) => UpdateTrigger::Automatic,
                _ = engine.trigger_update.notified() => {
                    info!(target: "updater", "Update triggered manually");
                    UpdateTrigger::Manual
                }
                res = cfg_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    continue;
                }
            }
        } else {
            let Some(trigger) = park_while_disabled(&engine.trigger_update, &mut cfg_rx).await
            else {
                return;
            };
            trigger
        };

        if engine.is_draining() {
            return;
        }
        let outcome = run_update_cycle(&engine, trigger).await;
        if outcome != CycleOutcome::Disabled {
            last_outcome = outcome;
            last_end = Instant::now();
        }
    }
}

async fn run_update_cycle(engine: &Arc<Engine>, trigger: UpdateTrigger) -> CycleOutcome {
    let mut ready_rx = engine.targets.ready_client();
    // See docs/adr/0007-worker-target-admission.md
    let Some(client) = ready_rx.borrow_and_update().clone() else {
        debug!(target: "updater", "No backend session; deferring update cycle");
        return CycleOutcome::NoSession;
    };

    let cfg = engine.config();
    if !trigger.allowed(&cfg) {
        return CycleOutcome::Disabled;
    }
    let pause_search = cfg.search_module;
    run_connected_cycle(engine, pause_search, async {
        let fetch = async {
            if pause_search {
                tokio::time::sleep(SEARCH_SETTLE).await;
            }
            let cfg = engine.config();
            if ready_rx.has_changed().unwrap_or(true) {
                return Err(CycleOutcome::NoSession);
            }
            if !trigger.allowed(&cfg) {
                return Err(CycleOutcome::Disabled);
            }
            let stream = start_fetch(
                engine,
                engine.targets.update_targets(client, cfg.update_filter),
            )
            .await?;
            Ok((cfg.update_concurrency, stream))
        };
        let mut disconnected = ready_rx.clone();
        tokio::select! {
            biased;
            _ = disconnected.changed() => Err(CycleOutcome::NoSession),
            result = fetch => result,
        }
    })
    .await
}

async fn run_connected_cycle<S: Stream<Item = anyhow::Result<UpdateTargetItem>>>(
    engine: &Arc<Engine>,
    pause_search: bool,
    fetch_targets: impl Future<Output = Result<(u32, S), CycleOutcome>>,
) -> CycleOutcome {
    let mut abort_rx = engine.abort_tx.subscribe();
    if pause_search {
        info!(target: "updater", "Pausing search");
        engine.set_updater_paused(true);
    }

    let outcome = tokio::select! {
        outcome = cycle_body(engine, fetch_targets) => outcome,
        _ = abort_rx.changed() => CycleOutcome::Aborted,
    };

    engine.updating.store(false, Ordering::Relaxed);
    if outcome == CycleOutcome::Completed {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        engine.last_update_unix.store(now, Ordering::Relaxed);
    }
    info!(target: "updater", ?outcome, "Update cycle ended");

    if pause_search {
        engine.set_updater_paused(false);
        info!(target: "updater", "Resuming search");
    }
    outcome
}

async fn start_fetch<S>(
    engine: &Engine,
    fetch: impl Future<Output = anyhow::Result<S>>,
) -> Result<S, CycleOutcome> {
    engine.updating.store(true, Ordering::Relaxed);
    info!(target: "updater", "Starting update cycle");
    engine.update_total.store(0, Ordering::Relaxed);
    engine.update_done.store(0, Ordering::Relaxed);
    fetch.await.map_err(|e| {
        error!(target: "updater", "Failed to fetch update targets: {}", e);
        CycleOutcome::FetchFailed
    })
}

async fn cycle_body<S: Stream<Item = anyhow::Result<UpdateTargetItem>>>(
    engine: &Arc<Engine>,
    fetch_targets: impl Future<Output = Result<(u32, S), CycleOutcome>>,
) -> CycleOutcome {
    let (concurrency, stream) = match fetch_targets.await {
        Ok(fetched) => fetched,
        Err(outcome) => return outcome,
    };
    tokio::pin!(stream);

    let concurrency = match concurrency {
        0 => DEFAULT_UPDATE_CONCURRENCY,
        n => n as usize,
    };
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut set = JoinSet::new();

    let outcome = loop {
        let item = match timeout(TARGET_STREAM_IDLE, stream.next()).await {
            Ok(Some(Ok(item))) => item,
            Ok(None) => break CycleOutcome::Completed,
            Ok(Some(Err(e))) => {
                error!(target: "updater", "target stream error: {}", e);
                break CycleOutcome::StreamFailed;
            }
            Err(_) => {
                error!(target: "updater", "target stream stalled; ending cycle");
                break CycleOutcome::StreamTimedOut;
            }
        };
        let target = match item {
            UpdateTargetItem::Total(n) => {
                engine.update_total.store(n, Ordering::Relaxed);
                continue;
            }
            UpdateTargetItem::Target(target) => target,
        };
        let Some(port) = engine.admit_target(&target.ip, target.port) else {
            engine.update_done.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let Ok(permit) = semaphore.clone().acquire_owned().await else {
            break CycleOutcome::Aborted;
        };
        while set.try_join_next().is_some() {}
        let engine = engine.clone();
        set.spawn(async move {
            let _permit = permit;
            engine.ping(target.ip, port, target.with_connection).await;
            engine.update_done.fetch_add(1, Ordering::Relaxed);
        });
    };
    while set.join_next().await.is_some() {}
    outcome
}

#[cfg(test)]
mod tests {
    use super::super::tests::{rc, test_engine};
    use super::*;
    use tokio_stream::{iter, pending};

    const PREVIOUS_UPDATE_UNIX: i64 = 1;

    fn stopped_engine(search_module: bool) -> (Arc<Engine>, RuntimeConfig) {
        let mut cfg = rc(true, 0);
        cfg.search_module = search_module;
        let (engine, _outbox) = test_engine(cfg.clone(), &[]);
        engine
            .last_update_unix
            .store(PREVIOUS_UPDATE_UNIX, Ordering::Relaxed);
        (engine, cfg)
    }

    fn assert_previous_completion(engine: &Engine) {
        assert!(!engine.updating.load(Ordering::Relaxed));
        assert_eq!(
            engine.last_update_unix.load(Ordering::Relaxed),
            PREVIOUS_UPDATE_UNIX
        );
    }

    async fn park(
        trigger: &Notify,
        rx: &mut watch::Receiver<RuntimeConfig>,
        ms: u64,
    ) -> Result<Option<UpdateTrigger>, tokio::time::error::Elapsed> {
        timeout(Duration::from_millis(ms), park_while_disabled(trigger, rx)).await
    }

    async fn run_test_cycle<S: Stream<Item = anyhow::Result<UpdateTargetItem>>>(
        engine: &Arc<Engine>,
        cfg: &RuntimeConfig,
        fetch: impl Future<Output = anyhow::Result<S>>,
    ) -> CycleOutcome {
        run_connected_cycle(engine, cfg.search_module, async {
            let stream = start_fetch(engine, fetch).await?;
            Ok((cfg.update_concurrency, stream))
        })
        .await
    }

    #[tokio::test]
    async fn park_returns_on_manual_trigger_when_disabled() {
        let trigger = Notify::new();
        let (_tx, mut rx) = watch::channel(rc(false, 0));
        trigger.notify_one();
        assert_eq!(
            park(&trigger, &mut rx, 500).await.unwrap(),
            Some(UpdateTrigger::Manual)
        );
    }

    #[tokio::test]
    async fn park_returns_when_module_enabled() {
        let trigger = Notify::new();
        let (tx, mut rx) = watch::channel(rc(false, 0));
        tx.send(rc(true, 0)).unwrap();
        assert_eq!(
            park(&trigger, &mut rx, 500).await.unwrap(),
            Some(UpdateTrigger::Automatic)
        );
    }

    #[tokio::test]
    async fn park_ignores_unrelated_change_while_disabled() {
        let trigger = Notify::new();
        let (tx, mut rx) = watch::channel(rc(false, 0));
        tx.send(rc(false, 8)).unwrap();
        assert!(park(&trigger, &mut rx, 150).await.is_err());
        trigger.notify_one();
        assert_eq!(
            park(&trigger, &mut rx, 500).await.unwrap(),
            Some(UpdateTrigger::Manual)
        );
    }

    #[tokio::test]
    async fn park_returns_none_when_config_channel_closes() {
        let trigger = Notify::new();
        let (tx, mut rx) = watch::channel(rc(false, 0));
        drop(tx);
        assert_eq!(park(&trigger, &mut rx, 500).await.unwrap(), None);
    }

    #[test]
    fn wait_preserves_retry_and_normal_intervals() {
        use CycleOutcome::*;

        let mut cfg = rc(true, 0);
        cfg.update_interval_secs = 42;
        for outcome in [NoSession, FetchFailed] {
            assert_eq!(wait_secs(&cfg, outcome), RETRY_INTERVAL_SECS);
        }
        for outcome in [Completed, StreamFailed, StreamTimedOut, Aborted] {
            cfg.update_interval_secs = 42;
            assert_eq!(wait_secs(&cfg, outcome), 42);
            cfg.update_interval_secs = 0;
            assert_eq!(wait_secs(&cfg, outcome), DEFAULT_UPDATE_INTERVAL_SECS);
        }
    }

    #[tokio::test]
    async fn cycle_without_a_session_does_not_pause_search() {
        let mut cfg = rc(true, 4);
        cfg.search_module = true;
        let (engine, _outbox) = test_engine(cfg, &[]);
        let outcome = timeout(
            Duration::from_secs(1),
            run_update_cycle(&engine, UpdateTrigger::Automatic),
        )
        .await
        .expect("must not wait out the search settle delay");
        assert_eq!(outcome, CycleOutcome::NoSession);
        assert!(engine.searching());
        assert_eq!(engine.last_update_unix.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn clean_target_stream_eof_records_completion() {
        let (engine, cfg) = stopped_engine(false);
        let stream = iter([Ok(UpdateTargetItem::Total(0))]);

        let outcome = run_test_cycle(&engine, &cfg, async { Ok(stream) }).await;
        assert_eq!(outcome, CycleOutcome::Completed);
        assert!(!engine.updating.load(Ordering::Relaxed));
        assert!(engine.last_update_unix.load(Ordering::Relaxed) > PREVIOUS_UPDATE_UNIX);
    }

    #[tokio::test]
    async fn fetch_failure_preserves_previous_completion() {
        let (engine, cfg) = stopped_engine(false);

        let outcome = run_test_cycle(&engine, &cfg, async {
            Err::<tokio_stream::Empty<_>, _>(anyhow::anyhow!("synthetic fetch failure"))
        })
        .await;

        assert_eq!(outcome, CycleOutcome::FetchFailed);
        assert_previous_completion(&engine);
    }

    #[tokio::test]
    async fn target_stream_error_preserves_previous_completion() {
        let (engine, cfg) = stopped_engine(false);
        let stream = iter([
            Ok(UpdateTargetItem::Total(0)),
            Err(anyhow::anyhow!("synthetic target stream failure")),
        ]);

        let outcome = run_test_cycle(&engine, &cfg, async { Ok(stream) }).await;
        assert_eq!(outcome, CycleOutcome::StreamFailed);
        assert_previous_completion(&engine);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_target_stream_preserves_previous_completion() {
        let (engine, cfg) = stopped_engine(false);
        let stream = iter([Ok(UpdateTargetItem::Total(0))]).chain(pending());
        let started = Instant::now();

        let outcome = timeout(
            TARGET_STREAM_IDLE + Duration::from_secs(1),
            run_test_cycle(&engine, &cfg, async { Ok(stream) }),
        )
        .await
        .expect("idle target stream should time out");

        assert_eq!(outcome, CycleOutcome::StreamTimedOut);
        assert!(started.elapsed() >= TARGET_STREAM_IDLE);
        assert_previous_completion(&engine);
    }

    #[tokio::test(start_paused = true)]
    async fn abort_preserves_previous_completion_and_resumes_search() {
        let (engine, cfg) = stopped_engine(true);
        let fetch_started = Notify::new();
        let cycle = run_test_cycle(&engine, &cfg, async {
            fetch_started.notify_one();
            Ok(pending())
        });
        let abort = async {
            fetch_started.notified().await;
            assert!(engine.updating.load(Ordering::Relaxed));
            assert!(!engine.searching());
            engine.abort_update();
        };

        let (outcome, ()) = timeout(Duration::from_secs(1), async { tokio::join!(cycle, abort) })
            .await
            .expect("abort should end the cycle promptly");

        assert_eq!(outcome, CycleOutcome::Aborted);
        assert!(engine.searching());
        assert_previous_completion(&engine);
    }

    #[tokio::test]
    async fn abort_while_idle_does_not_affect_a_later_subscriber() {
        let (engine, _outbox) = test_engine(rc(true, 0), &[]);
        engine.abort_update();
        let mut rx = engine.abort_tx.subscribe();
        assert!(
            timeout(Duration::from_millis(50), rx.changed())
                .await
                .is_err()
        );
        engine.abort_update();
        assert!(
            timeout(Duration::from_millis(50), rx.changed())
                .await
                .is_ok()
        );
    }
}
