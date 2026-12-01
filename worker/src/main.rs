use std::{
    process::ExitCode,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

mod config;
mod config_store;
mod engine;
mod grpc_backend;
mod outbox;
mod packets;
mod report;
mod server_actions;

use engine::Engine;
use grpc_backend::{SessionContext, SessionLink};
use outbox::Outbox;

const MIN_BACKOFF: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const STABLE_SESSION: Duration = Duration::from_secs(60);
// Must fit inside docker stop's default 10s grace period.
const DRAIN_PROBES: Duration = Duration::from_secs(4);
const DRAIN_TOTAL: Duration = Duration::from_secs(8);

#[tokio::main]
async fn main() -> ExitCode {
    match start().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("worker failed to start: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn start() -> anyhow::Result<()> {
    let config =
        config::Config::load().map_err(|e| anyhow::anyhow!("failed to load worker config: {e}"))?;
    let worker_cfg = config
        .worker
        .clone()
        .ok_or_else(|| anyhow::anyhow!("missing [worker] section in worker config"))?;
    if worker_cfg.backend_url.is_none() {
        anyhow::bail!("[worker].backend_url is required");
    }

    tracing_subscriber::registry()
        .with(fmt::layer())
        .with(
            EnvFilter::new(worker_cfg.log_level.as_deref().unwrap_or("info"))
                .add_directive("h2=warn".parse()?),
        )
        .init();

    tracing::info!("mine_search worker starting");

    let config_path = config::config_path();
    let worker_id = resolve_worker_id(&worker_cfg, &config_path);
    tracing::info!("worker id: {worker_id}");

    // Fail closed: a configured opt-out list that can't be read must not be ignored.
    let exclusion_source = worker_cfg.exclusion_source(&config_path);
    let exclusions = exclusion_source.load()?;
    if exclusions.range_count() > 0 {
        tracing::info!("honouring {} exclusion range(s)", exclusions.range_count());
    }

    let outbox = Outbox::open(config_path.with_file_name("outbox.log"))?;
    let (engine, link) = grpc_backend::build_engine(
        &worker_cfg,
        &worker_id,
        outbox.clone(),
        exclusion_source,
        exclusions,
    );

    let ctx = SessionContext {
        name: Mutex::new(worker_cfg.name.clone()),
        cfg: worker_cfg,
        worker_id,
        config_path,
        config_write_pending: Default::default(),
        outbox: outbox.clone(),
        engine: engine.clone(),
        link: link.clone(),
    };

    let services = async {
        tokio::select! {
            _ = maintain_session(&ctx) => {}
            _ = outbox.maintain_journal() => {}
        }
    };
    tokio::pin!(services);
    tokio::select! {
        _ = &mut services => {}
        _ = shutdown_signal() => {
            tokio::select! {
                _ = &mut services => {}
                _ = drain(&engine, &outbox, &link) => {}
            }
        }
    }
    Ok(())
}

async fn maintain_session(ctx: &SessionContext) {
    let mut backoff = MIN_BACKOFF;
    loop {
        let started = Instant::now();
        let Err(e) = grpc_backend::run(ctx).await;
        if started.elapsed() >= STABLE_SESSION {
            backoff = MIN_BACKOFF;
        }
        let wait = backoff + Duration::from_millis(rand::random_range(0..1000));
        tracing::warn!("session ended: {e}; reconnecting in {}s", wait.as_secs());
        tokio::time::sleep(wait).await;
        backoff = next_backoff(backoff);
    }
}

fn next_backoff(current: Duration) -> Duration {
    (current * 2).min(MAX_BACKOFF)
}

async fn drain(engine: &Arc<Engine>, outbox: &Outbox, link: &SessionLink) {
    let started = Instant::now();
    tracing::info!("shutdown requested; draining");
    engine.begin_drain();
    if !engine.wait_idle(DRAIN_PROBES).await {
        tracing::warn!(
            "cancelling probes still running after {}s",
            DRAIN_PROBES.as_secs()
        );
    }
    engine.stop().await;

    while outbox.stats().pending > 0 && link.connected() && started.elapsed() < DRAIN_TOTAL {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    engine::log_stats(engine);
    tracing::info!(
        "drain finished with {} pending result(s)",
        outbox.stats().pending
    );
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
                return;
            }
            Err(e) => tracing::warn!("could not install SIGTERM handler: {e}"),
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn resolve_worker_id(cfg: &config::WorkerConfig, config_path: &std::path::Path) -> String {
    if let Some(id) = cfg.id.clone().filter(|s| !s.is_empty()) {
        return id;
    }
    let id = uuid::Uuid::new_v4().to_string();
    config_store::persist_id(config_path, &id);
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        assert_eq!(next_backoff(MIN_BACKOFF), Duration::from_secs(10));
        assert_eq!(next_backoff(Duration::from_secs(40)), MAX_BACKOFF);
        assert_eq!(next_backoff(MAX_BACKOFF), MAX_BACKOFF);
    }

    #[test]
    fn drain_fits_the_container_stop_window() {
        assert!(DRAIN_PROBES < DRAIN_TOTAL && DRAIN_TOTAL < Duration::from_secs(10));
    }
}
