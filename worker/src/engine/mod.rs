mod search;
mod update;

use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    sync::{Notify, watch},
    task::JoinHandle,
    time::timeout,
};
use tracing::{info, warn};
use worker::exclusions::{ExclusionSource, Exclusions};

use crate::{
    grpc_backend::{GrpcSink, GrpcTargetSource, discovery_filter_to_proto, filter_to_proto},
    report::{PROBE_BUDGET, is_local_error, probe},
};

pub const MAX_THREADS: i32 = 10000;
pub const MAX_UPDATE_CONCURRENCY: u32 = 10000;

const EXCLUSION_RELOAD_INTERVAL: Duration = Duration::from_secs(60);
const STATS_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeConfig {
    pub threads: i32,
    pub search_module: bool,
    pub update_module: bool,
    pub update_with_connection: bool,
    pub update_interval_secs: u32,
    pub update_concurrency: u32,
    pub update_filter: proto::worker::ServerFilter,
    pub search_filter: proto::worker::DiscoveryFilter,
}

impl RuntimeConfig {
    pub fn normalized(mut self) -> Self {
        self.threads = self.threads.clamp(0, MAX_THREADS);
        self.update_concurrency = self.update_concurrency.min(MAX_UPDATE_CONCURRENCY);
        self
    }
}

impl From<&crate::config::WorkerConfig> for RuntimeConfig {
    fn from(c: &crate::config::WorkerConfig) -> Self {
        Self {
            threads: c.threads,
            search_module: c.search_module,
            update_module: c.update_module,
            update_with_connection: c.update_with_connection,
            update_interval_secs: c.update_interval_secs,
            update_concurrency: c.update_concurrency,
            update_filter: filter_to_proto(&c.update_filter),
            search_filter: discovery_filter_to_proto(&c.search_filter),
        }
        .normalized()
    }
}

#[derive(Debug, Clone)]
pub struct UpdateTarget {
    pub ip: String,
    pub port: i32,
    pub with_connection: bool,
}

#[derive(Debug, Clone)]
pub enum UpdateTargetItem {
    Total(u64),
    Target(UpdateTarget),
}

#[derive(Default)]
pub struct Stats {
    pub excluded_skipped: AtomicU64,
    pub local_errors: AtomicU64,
    pub probe_failures: AtomicU64,
}

pub struct Engine {
    pub sink: GrpcSink,
    pub targets: GrpcTargetSource,
    pub started: Instant,
    cfg_tx: watch::Sender<RuntimeConfig>,
    pause_tx: watch::Sender<bool>,
    manual_paused: AtomicBool,
    updater_paused: AtomicBool,
    trigger_update: Notify,
    abort_tx: watch::Sender<u64>,
    exclusion_source: ExclusionSource,
    exclusions: RwLock<Arc<Exclusions>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    in_flight: AtomicU64,
    draining: AtomicBool,
    pub stats: Stats,
    pub servers_found: AtomicU64,
    pub ips_scanned: AtomicU64,
    pub updating: AtomicBool,
    pub update_done: AtomicU64,
    pub update_total: AtomicU64,
    pub last_update_unix: AtomicI64,
}

pub(crate) struct ProbeGuard<'a>(&'a AtomicU64);

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Engine {
    pub fn new(
        sink: GrpcSink,
        targets: GrpcTargetSource,
        cfg: RuntimeConfig,
        exclusion_source: ExclusionSource,
        exclusions: Exclusions,
    ) -> Arc<Self> {
        let (cfg_tx, _) = watch::channel(cfg);
        let (pause_tx, _) = watch::channel(false);
        let (abort_tx, _) = watch::channel(0);
        Arc::new(Self {
            sink,
            targets,
            started: Instant::now(),
            cfg_tx,
            pause_tx,
            manual_paused: AtomicBool::new(false),
            updater_paused: AtomicBool::new(false),
            trigger_update: Notify::new(),
            abort_tx,
            exclusion_source,
            exclusions: RwLock::new(Arc::new(exclusions)),
            tasks: Mutex::new(Vec::new()),
            in_flight: AtomicU64::new(0),
            draining: AtomicBool::new(false),
            stats: Stats::default(),
            servers_found: AtomicU64::new(0),
            ips_scanned: AtomicU64::new(0),
            updating: AtomicBool::new(false),
            update_done: AtomicU64::new(0),
            update_total: AtomicU64::new(0),
            last_update_unix: AtomicI64::new(0),
        })
    }

    pub fn config(&self) -> RuntimeConfig {
        self.cfg_tx.borrow().clone()
    }

    pub fn set_config(&self, cfg: RuntimeConfig) {
        if *self.cfg_tx.borrow() == cfg {
            return;
        }
        info!("applying config: {:?}", cfg);
        self.cfg_tx.send_replace(cfg);
    }

    pub fn searching(&self) -> bool {
        self.config().search_module && !*self.pause_tx.borrow()
    }

    pub fn set_paused(&self, paused: bool) {
        if self.is_draining() && !paused {
            return;
        }
        self.manual_paused.store(paused, Ordering::Relaxed);
        self.refresh_pause();
    }

    fn refresh_pause(&self) {
        let effective = self.manual_paused.load(Ordering::Relaxed)
            || self.updater_paused.load(Ordering::Relaxed);
        self.pause_tx.send_replace(effective);
    }

    fn set_updater_paused(&self, paused: bool) {
        self.updater_paused.store(paused, Ordering::Relaxed);
        self.refresh_pause();
    }

    pub fn trigger_update(&self) {
        self.trigger_update.notify_one();
    }

    pub fn abort_update(&self) {
        self.abort_tx.send_modify(|generation| *generation += 1);
    }

    pub fn start(self: &Arc<Self>) {
        let mut handles = vec![
            tokio::spawn(search::supervisor(self.clone())),
            tokio::spawn(update::update_loop(self.clone())),
            tokio::spawn(stats_reporter(self.clone())),
        ];
        if self.exclusion_source.file.is_some() {
            handles.push(tokio::spawn(exclusion_reloader(self.clone())));
        }
        *self.tasks.lock().unwrap_or_else(|e| e.into_inner()) = handles;
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Relaxed)
    }

    pub fn begin_drain(&self) {
        self.draining.store(true, Ordering::Relaxed);
        self.set_paused(true);
        self.abort_update();
    }

    pub async fn wait_idle(&self, max: Duration) -> bool {
        let deadline = Instant::now() + max;
        while self.in_flight.load(Ordering::Relaxed) > 0 {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        true
    }

    pub async fn stop(&self) {
        let handles = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|e| e.into_inner()));
        for handle in &handles {
            handle.abort();
        }
        for handle in handles {
            let _ = handle.await;
        }
    }

    pub(crate) fn track_probe(&self) -> ProbeGuard<'_> {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        ProbeGuard(&self.in_flight)
    }

    fn current_exclusions(&self) -> Arc<Exclusions> {
        self.exclusions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn excludes(&self, ip: std::net::Ipv4Addr) -> bool {
        let excluded = self.current_exclusions().contains(ip);
        if excluded {
            self.stats.excluded_skipped.fetch_add(1, Ordering::Relaxed);
        }
        excluded
    }

    pub fn admit_target(&self, ip: &str, port: i32) -> Option<u16> {
        if !worker::is_probeable_ip(ip) {
            return None;
        }
        let port = worker::valid_port(port)?;
        if self.current_exclusions().contains_str(ip) {
            self.stats.excluded_skipped.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        Some(port)
    }

    pub async fn scan(&self, ip: String, port: u16) {
        let _guard = self.track_probe();
        self.ips_scanned.fetch_add(1, Ordering::Relaxed);
        match timeout(PROBE_BUDGET, probe(&ip, port, None, true, true)).await {
            Ok(Ok(report)) => {
                self.servers_found.fetch_add(1, Ordering::Relaxed);
                self.sink.discovered(report).await;
            }
            Ok(Err(e)) => self.note_probe_error(&e),
            Err(_) => {
                self.stats.probe_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub async fn ping(&self, ip: String, port: u16, with_connection: bool) {
        let _guard = self.track_probe();
        match timeout(PROBE_BUDGET, probe(&ip, port, None, with_connection, false)).await {
            Ok(Ok(report)) => self.sink.updated(report).await,
            Ok(Err(e)) if is_local_error(&e) => self.note_probe_error(&e),
            Ok(Err(e)) => {
                self.note_probe_error(&e);
                self.sink.offline(&ip, port).await;
            }
            Err(_) => {
                self.stats.probe_failures.fetch_add(1, Ordering::Relaxed);
                self.sink.offline(&ip, port).await;
            }
        }
    }

    pub(crate) fn note_probe_error(&self, err: &anyhow::Error) {
        let counter = if is_local_error(err) {
            &self.stats.local_errors
        } else {
            &self.stats.probe_failures
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

async fn exclusion_reloader(engine: Arc<Engine>) {
    let mut interval = tokio::time::interval(EXCLUSION_RELOAD_INTERVAL);
    interval.tick().await;
    loop {
        interval.tick().await;
        match engine.exclusion_source.reload().await {
            Ok(fresh) => {
                let mut current = engine.exclusions.write().unwrap_or_else(|e| e.into_inner());
                if **current != fresh {
                    info!("exclusions reloaded: {} range(s)", fresh.range_count());
                    *current = Arc::new(fresh);
                }
            }
            Err(e) => warn!("keeping previous exclusions; reload failed: {e:#}"),
        }
    }
}

async fn stats_reporter(engine: Arc<Engine>) {
    let mut interval = tokio::time::interval(STATS_INTERVAL);
    interval.tick().await;
    loop {
        interval.tick().await;
        log_stats(&engine);
    }
}

pub fn log_stats(engine: &Engine) {
    let outbox = engine.sink.outbox_stats();
    info!(
        target: "stats",
        scanned = engine.ips_scanned.load(Ordering::Relaxed),
        found = engine.servers_found.load(Ordering::Relaxed),
        in_flight = engine.in_flight.load(Ordering::Relaxed),
        excluded_skipped = engine.stats.excluded_skipped.load(Ordering::Relaxed),
        probe_failures = engine.stats.probe_failures.load(Ordering::Relaxed),
        local_errors = engine.stats.local_errors.load(Ordering::Relaxed),
        outbox_pending = outbox.pending,
        outbox_bytes = outbox.bytes,
        outbox_evicted = outbox.evicted,
        outbox_expired = outbox.expired,
        "worker stats"
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{grpc_backend::new_parts, outbox::Outbox};

    pub(crate) fn watch_config(engine: &Engine) -> watch::Receiver<RuntimeConfig> {
        engine.cfg_tx.subscribe()
    }

    pub(crate) fn rc(update_module: bool, threads: i32) -> RuntimeConfig {
        RuntimeConfig {
            threads,
            search_module: false,
            update_module,
            update_with_connection: false,
            update_interval_secs: 600,
            update_concurrency: 50,
            update_filter: proto::worker::ServerFilter::default(),
            search_filter: proto::worker::DiscoveryFilter::default(),
        }
    }

    pub(crate) fn test_engine(cfg: RuntimeConfig, exclude: &[&str]) -> (Arc<Engine>, Outbox) {
        let path = std::env::temp_dir().join(format!("engine-test-{}.log", uuid::Uuid::new_v4()));
        let outbox = Outbox::open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let (sink, targets, _link) = new_parts("test", outbox.clone());
        let exclusions = Exclusions::parse(exclude.iter().copied()).unwrap();
        (
            Engine::new(sink, targets, cfg, ExclusionSource::default(), exclusions),
            outbox,
        )
    }

    #[test]
    fn normalized_clamps_out_of_range_values() {
        let mut cfg = rc(false, i32::MAX);
        cfg.update_concurrency = u32::MAX;
        let cfg = cfg.normalized();
        assert_eq!(cfg.threads, MAX_THREADS);
        assert_eq!(cfg.update_concurrency, MAX_UPDATE_CONCURRENCY);
        assert_eq!(rc(false, -3).normalized().threads, 0);
    }

    #[tokio::test]
    async fn admit_target_applies_every_guard() {
        let (engine, _outbox) = test_engine(rc(false, 0), &["127.0.0.2"]);
        assert_eq!(engine.admit_target("8.8.8.8", 25565), Some(25565));
        assert_eq!(engine.admit_target("127.0.0.1", 25565), Some(25565));
        assert_eq!(engine.admit_target("224.0.0.1", 25565), None);
        assert_eq!(engine.admit_target("8.8.8.8", 70000), None);
        assert_eq!(engine.admit_target("127.0.0.2", 25565), None);
        assert_eq!(engine.stats.excluded_skipped.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn drain_pause_cannot_be_undone_by_resume() {
        let (engine, _outbox) = test_engine(rc(false, 0), &[]);
        engine.begin_drain();
        engine.set_paused(false);
        assert!(*engine.pause_tx.borrow());
    }

    #[tokio::test]
    async fn wait_idle_reports_stuck_probes() {
        let (engine, _outbox) = test_engine(rc(false, 0), &[]);
        assert!(engine.wait_idle(Duration::from_millis(10)).await);
        let guard = engine.track_probe();
        assert!(!engine.wait_idle(Duration::from_millis(50)).await);
        drop(guard);
        assert!(engine.wait_idle(Duration::from_millis(50)).await);
    }
}
