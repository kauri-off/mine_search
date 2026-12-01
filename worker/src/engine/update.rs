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
enum CycleOutcome {
    Completed,
    NoSession,
    FetchFailed,
    StreamFailed,
    StreamTimedOut,
    Aborted,
}

async fn park_while_disabled(
    trigger: &Notify,
    cfg_rx: &mut watch::Receiver<RuntimeConfig>,
) -> bool {
    loop {
        tokio::select! {
            _ = trigger.notified() => return true,
            res = cfg_rx.changed() => {
                if res.is_err() {
                    return false;
                }
                if cfg_rx.borrow().update_module {
                    return true;
                }
            }
        }
    }
}

fn wait_secs(cfg: &RuntimeConfig, last_outcome: Option<CycleOutcome>) -> u64 {
    if matches!(
        last_outcome,
        Some(CycleOutcome::NoSession | CycleOutcome::FetchFailed)
    ) {
        RETRY_INTERVAL_SECS
    } else if cfg.update_interval_secs == 0 {
        DEFAULT_UPDATE_INTERVAL_SECS
    } else {
        cfg.update_interval_secs as u64
    }
}

pub(super) async fn update_loop(engine: Arc<Engine>) {
    let mut cfg_rx = engine.cfg_tx.subscribe();
    // The engine starts before the first session is up.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let mut run_now = engine.config().update_module;
    let mut last_outcome = None;
    let mut last_end = Instant::now();

    loop {
        if !run_now {
            let cfg = engine.config();
            if cfg.update_module {
                let due = last_end + Duration::from_secs(wait_secs(&cfg, last_outcome));
                tokio::select! {
                    _ = sleep_until(due) => {}
                    _ = engine.trigger_update.notified() => {
                        info!(target: "updater", "Update triggered manually");
                    }
                    res = cfg_rx.changed() => {
                        if res.is_err() {
                            return;
                        }
                        continue;
                    }
                }
            } else if !park_while_disabled(&engine.trigger_update, &mut cfg_rx).await {
                return;
            }
        }
        run_now = false;

        if engine.is_draining() {
            return;
        }
        last_outcome = Some(run_update_cycle(&engine).await);
        last_end = Instant::now();
    }
}

async fn run_update_cycle(engine: &Arc<Engine>) -> CycleOutcome {
    // Pausing search with no link would only starve it while reconnecting.
    if !engine.targets.connected() {
        debug!(target: "updater", "No backend session; deferring update cycle");
        return CycleOutcome::NoSession;
    }

    let cfg = engine.config();
    run_connected_cycle(engine, &cfg, async {
        engine
            .targets
            .update_targets(cfg.update_filter.clone())
            .await
    })
    .await
}

async fn run_connected_cycle<S: Stream<Item = anyhow::Result<UpdateTargetItem>>>(
    engine: &Arc<Engine>,
    cfg: &RuntimeConfig,
    fetch_targets: impl Future<Output = anyhow::Result<S>>,
) -> CycleOutcome {
    let mut abort_rx = engine.abort_tx.subscribe();
    if cfg.search_module {
        info!(target: "updater", "Pausing search");
        engine.set_updater_paused(true);
    }

    let outcome = tokio::select! {
        outcome = cycle_body(engine, cfg, fetch_targets) => outcome,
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

    if cfg.search_module {
        engine.set_updater_paused(false);
        info!(target: "updater", "Resuming search");
    }
    outcome
}

async fn cycle_body<S: Stream<Item = anyhow::Result<UpdateTargetItem>>>(
    engine: &Arc<Engine>,
    cfg: &RuntimeConfig,
    fetch_targets: impl Future<Output = anyhow::Result<S>>,
) -> CycleOutcome {
    if cfg.search_module {
        tokio::time::sleep(SEARCH_SETTLE).await;
    }
    engine.updating.store(true, Ordering::Relaxed);
    info!(target: "updater", "Starting update cycle");
    engine.update_total.store(0, Ordering::Relaxed);
    engine.update_done.store(0, Ordering::Relaxed);

    let stream = match fetch_targets.await {
        Ok(stream) => stream,
        Err(e) => {
            error!(target: "updater", "Failed to fetch update targets: {}", e);
            return CycleOutcome::FetchFailed;
        }
    };
    tokio::pin!(stream);

    let concurrency = match cfg.update_concurrency {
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
    ) -> Option<bool> {
        timeout(Duration::from_millis(ms), park_while_disabled(trigger, rx))
            .await
            .ok()
    }

    #[tokio::test]
    async fn park_returns_on_manual_trigger_when_disabled() {
        let trigger = Notify::new();
        let (_tx, mut rx) = watch::channel(rc(false, 0));
        trigger.notify_one();
        assert_eq!(park(&trigger, &mut rx, 500).await, Some(true));
    }

    #[tokio::test]
    async fn park_returns_when_module_enabled() {
        let trigger = Notify::new();
        let (tx, mut rx) = watch::channel(rc(false, 0));
        tx.send(rc(true, 0)).unwrap();
        assert_eq!(park(&trigger, &mut rx, 500).await, Some(true));
    }

    #[tokio::test]
    async fn park_ignores_unrelated_change_while_disabled() {
        let trigger = Notify::new();
        let (tx, mut rx) = watch::channel(rc(false, 0));
        tx.send(rc(false, 8)).unwrap();
        assert_eq!(park(&trigger, &mut rx, 150).await, None);
        trigger.notify_one();
        assert_eq!(park(&trigger, &mut rx, 500).await, Some(true));
    }

    #[tokio::test]
    async fn park_returns_false_when_config_channel_closes() {
        let trigger = Notify::new();
        let (tx, mut rx) = watch::channel(rc(false, 0));
        drop(tx);
        assert_eq!(park(&trigger, &mut rx, 500).await, Some(false));
    }

    #[test]
    fn wait_preserves_retry_and_normal_intervals() {
        use CycleOutcome::*;

        let mut cfg = rc(true, 0);
        cfg.update_interval_secs = 42;
        for outcome in [NoSession, FetchFailed] {
            assert_eq!(wait_secs(&cfg, Some(outcome)), RETRY_INTERVAL_SECS);
        }
        for outcome in [
            None,
            Some(Completed),
            Some(StreamFailed),
            Some(StreamTimedOut),
            Some(Aborted),
        ] {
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
        let outcome = timeout(Duration::from_secs(1), run_update_cycle(&engine))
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

        let outcome = run_connected_cycle(&engine, &cfg, async { Ok(stream) }).await;
        assert_eq!(outcome, CycleOutcome::Completed);
        assert!(!engine.updating.load(Ordering::Relaxed));
        assert!(engine.last_update_unix.load(Ordering::Relaxed) > PREVIOUS_UPDATE_UNIX);
    }

    #[tokio::test]
    async fn fetch_failure_preserves_previous_completion() {
        let (engine, cfg) = stopped_engine(false);

        let outcome = run_connected_cycle(&engine, &cfg, async {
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

        let outcome = run_connected_cycle(&engine, &cfg, async { Ok(stream) }).await;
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
            run_connected_cycle(&engine, &cfg, async { Ok(stream) }),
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
        let cycle = run_connected_cycle(&engine, &cfg, async {
            fetch_started.notify_one();
            Ok(pending())
        });
        let abort = async {
            fetch_started.notified().await;
            assert!(engine.updating.load(Ordering::Relaxed));
            assert!(!engine.searching());
            engine.abort_update();
        };

        let (outcome, ()) = timeout(SEARCH_SETTLE + Duration::from_secs(1), async {
            tokio::join!(cycle, abort)
        })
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
