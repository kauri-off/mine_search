use std::{
    convert::Infallible,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};

use anyhow::anyhow;
use proto::worker::{
    Control, Heartbeat, Register, ServerCommand, WorkerConfig as PbConfig, WorkerMessage,
    WorkerMetrics, server_command, worker_control_client::WorkerControlClient, worker_message,
};
use tokio::{
    sync::{Semaphore, mpsc},
    task::JoinSet,
};
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::{Certificate, Channel, ClientTlsConfig};
use tracing::{debug, info, warn};
use worker::exclusions::{ExclusionSource, Exclusions};

use super::{
    convert::{proto_to_runtime, runtime_to_proto},
    link::{AuthInterceptor, SessionLink, new_parts},
};
use crate::{
    config::WorkerConfig,
    config_store,
    engine::{Engine, RuntimeConfig},
    outbox::Outbox,
};

const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const RESEND_AFTER: Duration = Duration::from_secs(60);
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(20);
const TCP_KEEPALIVE: Duration = Duration::from_secs(60);
const MAX_ON_DEMAND_PROBES: usize = 256;
// Paced because the backend drops results that overflow its 1024-slot writer queue.
const REPLAY_BATCH: usize = 256;
const REPLAY_BATCH_GAP: Duration = Duration::from_millis(250);

pub struct SessionContext {
    pub cfg: WorkerConfig,
    pub worker_id: String,
    pub config_path: PathBuf,
    pub outbox: Outbox,
    pub engine: Arc<Engine>,
    pub link: SessionLink,
    pub name: Mutex<Option<String>>,
}

struct SessionGuard {
    handles: Vec<tokio::task::JoinHandle<()>>,
    link: SessionLink,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        for h in &self.handles {
            h.abort();
        }
        self.link.clear();
    }
}

async fn build_channel(url: &str, cfg: &WorkerConfig) -> anyhow::Result<Channel> {
    let mut endpoint = Channel::from_shared(url.to_string())?
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(Some(TCP_KEEPALIVE))
        .http2_keep_alive_interval(KEEPALIVE_INTERVAL)
        .keep_alive_timeout(KEEPALIVE_TIMEOUT)
        .keep_alive_while_idle(true);
    if url.starts_with("https") {
        let mut tls = ClientTlsConfig::new().with_webpki_roots();
        if let Some(ca) = &cfg.tls_ca {
            tls = tls.ca_certificate(Certificate::from_pem(std::fs::read(ca)?));
        }
        endpoint = endpoint.tls_config(tls)?;
    }
    if cfg.insecure.unwrap_or(false) {
        warn!("[worker].insecure is set but certificate verification cannot be disabled; ignoring");
    }
    Ok(endpoint.connect().await?)
}

pub fn build_engine(
    cfg: &WorkerConfig,
    worker_id: &str,
    outbox: Outbox,
    exclusion_source: ExclusionSource,
    exclusions: Exclusions,
) -> (Arc<Engine>, SessionLink) {
    let (sink, targets, link) = new_parts(worker_id, outbox);
    let engine = Engine::new(
        sink,
        targets,
        RuntimeConfig::from(cfg),
        exclusion_source,
        exclusions,
    );
    engine.start();
    (engine, link)
}

pub async fn run(ctx: &SessionContext) -> anyhow::Result<Infallible> {
    let backend_url = ctx
        .cfg
        .backend_url
        .clone()
        .ok_or_else(|| anyhow!("[worker].backend_url is required in gRPC mode"))?;

    info!("connecting to backend at {backend_url}");
    let channel = build_channel(&backend_url, &ctx.cfg).await?;
    let interceptor = AuthInterceptor {
        token: ctx.cfg.token.clone(),
    };
    let client = WorkerControlClient::with_interceptor(channel, interceptor);

    let (msg_tx, msg_rx) = mpsc::channel::<WorkerMessage>(256);

    // Reports live values: a retune since startup must not be reverted on reconnect.
    let name = ctx
        .name
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    msg_tx
        .send(WorkerMessage {
            kind: Some(worker_message::Kind::Register(Register {
                worker_id: ctx.worker_id.clone(),
                name,
                config: Some(runtime_to_proto(&ctx.engine.config())),
            })),
        })
        .await?;

    let mut session_client = client.clone();
    let mut inbound = session_client
        .session(ReceiverStream::new(msg_rx))
        .await?
        .into_inner();

    ctx.link.set(msg_tx.clone(), client);
    let _guard = SessionGuard {
        handles: vec![
            tokio::spawn(heartbeat(ctx.engine.clone(), msg_tx.clone())),
            tokio::spawn(replay_sweep(ctx.outbox.clone(), msg_tx.clone())),
            tokio::spawn(initial_replay(ctx.outbox.clone(), msg_tx.clone())),
        ],
        link: ctx.link.clone(),
    };

    info!(worker = %ctx.worker_id, "session established");

    let limiter = Arc::new(Semaphore::new(MAX_ON_DEMAND_PROBES));
    let mut cmd_tasks: JoinSet<()> = JoinSet::new();

    loop {
        let cmd = tokio::select! {
            _ = msg_tx.closed() => {
                return Err(anyhow!("session outbound channel closed by backend"));
            }
            msg = inbound.message() => match msg? {
                Some(cmd) => cmd,
                None => return Err(anyhow!("session stream closed by backend")),
            },
        };
        while cmd_tasks.try_join_next().is_some() {}
        handle_command(ctx, cmd, &limiter, &mut cmd_tasks).await;
    }
}

async fn handle_command(
    ctx: &SessionContext,
    cmd: ServerCommand,
    limiter: &Arc<Semaphore>,
    cmd_tasks: &mut JoinSet<()>,
) {
    match cmd.cmd {
        Some(server_command::Cmd::SetConfig(c)) => apply_config(ctx, &c).await,
        Some(server_command::Cmd::SetName(s)) => apply_name(ctx, s.name).await,
        Some(server_command::Cmd::Ack(ack)) => ctx.outbox.ack(&ack.result_id).await,
        Some(server_command::Cmd::Ping(p)) => {
            let Some(port) = ctx.engine.admit_target(&p.ip, p.port) else {
                warn!("ignoring ping to disallowed target {}:{}", p.ip, p.port);
                return;
            };
            let Ok(permit) = limiter.clone().acquire_owned().await else {
                return;
            };
            let engine = ctx.engine.clone();
            cmd_tasks.spawn(async move {
                let _permit = permit;
                engine.ping(p.ip, port, p.with_connection).await;
            });
        }
        Some(server_command::Cmd::Scan(s)) => {
            let Some(port) = ctx.engine.admit_target(&s.ip, s.port) else {
                warn!("ignoring scan of disallowed target {}:{}", s.ip, s.port);
                return;
            };
            let Ok(permit) = limiter.clone().acquire_owned().await else {
                return;
            };
            let engine = ctx.engine.clone();
            cmd_tasks.spawn(async move {
                let _permit = permit;
                engine.scan(s.ip, port).await;
            });
        }
        Some(server_command::Cmd::Control(ctrl)) => {
            match Control::try_from(ctrl).unwrap_or(Control::Unspecified) {
                Control::PauseSearch => ctx.engine.set_paused(true),
                Control::ResumeSearch => ctx.engine.set_paused(false),
                Control::AbortUpdate => ctx.engine.abort_update(),
                Control::TriggerUpdate => ctx.engine.trigger_update(),
                Control::Unspecified => {}
            }
        }
        None => {}
    }
}

async fn apply_config(ctx: &SessionContext, config: &PbConfig) {
    let runtime = proto_to_runtime(config);
    if ctx.engine.config() == runtime {
        return;
    }
    let path = ctx.config_path.clone();
    let persisted = runtime_to_proto(&runtime);
    run_blocking(move || config_store::persist_config(&path, &persisted)).await;
    ctx.engine.set_config(runtime);
}

async fn apply_name(ctx: &SessionContext, name: Option<String>) {
    let name = name.filter(|n| !n.is_empty());
    *ctx.name.lock().unwrap_or_else(PoisonError::into_inner) = name.clone();
    let path = ctx.config_path.clone();
    run_blocking(move || config_store::persist_name(&path, name.as_deref())).await;
}

async fn run_blocking(work: impl FnOnce() + Send + 'static) {
    if let Err(e) = tokio::task::spawn_blocking(work).await {
        warn!("config persistence task failed: {e}");
    }
}

async fn initial_replay(outbox: Outbox, tx: mpsc::Sender<WorkerMessage>) {
    replay(&outbox, &tx, outbox.due_ids(None).await).await;
}

async fn replay_sweep(outbox: Outbox, tx: mpsc::Sender<WorkerMessage>) {
    let mut interval = tokio::time::interval(SWEEP_INTERVAL);
    interval.tick().await;
    loop {
        interval.tick().await;
        let due = outbox.due_ids(Some(RESEND_AFTER)).await;
        if !replay(&outbox, &tx, due).await {
            return;
        }
    }
}

async fn replay(outbox: &Outbox, tx: &mpsc::Sender<WorkerMessage>, ids: Vec<String>) -> bool {
    for batch in ids.chunks(REPLAY_BATCH) {
        for id in batch {
            // An ack may have landed since the ids were collected.
            let Some(msg) = outbox.message(id) else {
                continue;
            };
            if tx.send((*msg).clone()).await.is_err() {
                return false;
            }
        }
        if batch.len() == REPLAY_BATCH {
            tokio::time::sleep(REPLAY_BATCH_GAP).await;
        }
    }
    true
}

async fn heartbeat(engine: Arc<Engine>, tx: mpsc::Sender<WorkerMessage>) {
    let mut prev_scanned = engine.ips_scanned.load(Ordering::Relaxed);
    let mut prev_update_done = engine.update_done.load(Ordering::Relaxed);
    let mut interval = tokio::time::interval(HEARTBEAT_PERIOD);

    loop {
        interval.tick().await;
        let scanned = engine.ips_scanned.load(Ordering::Relaxed);
        let rate = scanned.saturating_sub(prev_scanned) as f64 / HEARTBEAT_PERIOD.as_secs_f64();
        prev_scanned = scanned;

        let update_done = engine.update_done.load(Ordering::Relaxed);
        let update_rate =
            update_done.saturating_sub(prev_update_done) as f64 / HEARTBEAT_PERIOD.as_secs_f64();
        prev_update_done = update_done;

        let metrics = WorkerMetrics {
            servers_found: engine.servers_found.load(Ordering::Relaxed),
            scan_rate: rate,
            uptime_secs: engine.started.elapsed().as_secs(),
            searching: engine.searching(),
            updating: engine.updating.load(Ordering::Relaxed),
            update_done,
            update_total: engine.update_total.load(Ordering::Relaxed),
            update_rate,
            last_update_unix: engine.last_update_unix.load(Ordering::Relaxed),
        };

        let msg = WorkerMessage {
            kind: Some(worker_message::Kind::Heartbeat(Heartbeat {
                metrics: Some(metrics),
            })),
        };
        if tx.send(msg).await.is_err() {
            debug!("heartbeat channel closed");
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::{rc, test_engine};
    use proto::worker::{
        Ack, FetchUpdateTargetsRequest, FetchUpdateTargetsResponse, ScanResult, ServerOffline,
        scan_result,
        worker_control_server::{WorkerControl, WorkerControlServer},
    };
    use std::{pin::Pin, time::Instant};
    use tokio::net::TcpListener;
    use tokio_stream::{Stream, wrappers::TcpListenerStream};
    use tonic::{Request, Response, Status, Streaming, transport::Server};

    type Commands = mpsc::Sender<Result<ServerCommand, Status>>;

    struct MockBackend {
        seen: mpsc::Sender<(WorkerMessage, Commands)>,
    }

    #[tonic::async_trait]
    impl WorkerControl for MockBackend {
        type SessionStream = Pin<Box<dyn Stream<Item = Result<ServerCommand, Status>> + Send>>;
        type FetchUpdateTargetsStream =
            Pin<Box<dyn Stream<Item = Result<FetchUpdateTargetsResponse, Status>> + Send>>;

        async fn session(
            &self,
            request: Request<Streaming<WorkerMessage>>,
        ) -> Result<Response<Self::SessionStream>, Status> {
            let mut inbound = request.into_inner();
            let (tx, rx) = mpsc::channel(16);
            let seen = self.seen.clone();
            tokio::spawn(async move {
                while let Ok(Some(msg)) = inbound.message().await {
                    if seen.send((msg, tx.clone())).await.is_err() {
                        break;
                    }
                }
            });
            Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
        }

        async fn fetch_update_targets(
            &self,
            _request: Request<FetchUpdateTargetsRequest>,
        ) -> Result<Response<Self::FetchUpdateTargetsStream>, Status> {
            Err(Status::unimplemented("not used"))
        }
    }

    fn result(id: &str) -> WorkerMessage {
        WorkerMessage {
            kind: Some(worker_message::Kind::Result(ScanResult {
                outcome: Some(scan_result::Outcome::Offline(ServerOffline {
                    ip: "8.8.8.8".into(),
                })),
                result_id: id.into(),
            })),
        }
    }

    fn worker_config(url: String) -> WorkerConfig {
        toml::from_str::<WorkerConfig>(&format!("backend_url = \"{url}\"")).unwrap()
    }

    async fn next_non_heartbeat(
        rx: &mut mpsc::Receiver<(WorkerMessage, Commands)>,
    ) -> (WorkerMessage, Commands) {
        loop {
            let (msg, commands) = rx.recv().await.expect("mock backend closed");
            if !matches!(msg.kind, Some(worker_message::Kind::Heartbeat(_))) {
                return (msg, commands);
            }
        }
    }

    #[tokio::test]
    async fn session_registers_live_config_replays_and_applies_acks() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (seen_tx, mut seen_rx) = mpsc::channel(32);
        tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(MockBackend { seen: seen_tx }))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );

        let (engine, outbox) = test_engine(rc(false, 0), &[]);
        outbox.add("pending", result("pending")).await;
        let mut retuned = rc(false, 0);
        retuned.update_interval_secs = 1234;
        engine.set_config(retuned);

        let ctx = Arc::new(SessionContext {
            cfg: worker_config(format!("http://{addr}")),
            worker_id: "w1".into(),
            config_path: PathBuf::from("/nonexistent/worker.toml"),
            outbox: outbox.clone(),
            engine,
            link: SessionLink::default(),
            name: Mutex::new(Some("Renamed".into())),
        });
        let session = tokio::spawn({
            let ctx = ctx.clone();
            async move { run(&ctx).await }
        });

        let (first, commands) = next_non_heartbeat(&mut seen_rx).await;
        let Some(worker_message::Kind::Register(reg)) = first.kind else {
            panic!("register must be the first message");
        };
        assert_eq!(reg.name.as_deref(), Some("Renamed"));
        assert_eq!(reg.config.unwrap().update_interval_secs, 1234);

        let (second, _) = next_non_heartbeat(&mut seen_rx).await;
        assert_eq!(second, result("pending"));

        commands
            .send(Ok(ServerCommand {
                cmd: Some(server_command::Cmd::Ack(Ack {
                    result_id: "pending".into(),
                })),
            }))
            .await
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while outbox.stats().pending != 0 {
            assert!(Instant::now() < deadline, "ack was not applied");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        session.abort();
    }

    #[tokio::test]
    async fn replay_stops_when_the_session_is_gone() {
        let (_engine, outbox) = test_engine(rc(false, 0), &[]);
        outbox.add("a", result("a")).await;
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        assert!(!replay(&outbox, &tx, vec!["a".into()]).await);
    }

    #[tokio::test]
    async fn replay_skips_results_acked_in_the_meantime() {
        let (_engine, outbox) = test_engine(rc(false, 0), &[]);
        let (tx, mut rx) = mpsc::channel(4);
        assert!(replay(&outbox, &tx, vec!["gone".into()]).await);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn empty_name_clears_the_override() {
        let (engine, outbox) = test_engine(rc(false, 0), &[]);
        let ctx = SessionContext {
            cfg: worker_config("http://127.0.0.1:1".into()),
            worker_id: "w".into(),
            config_path: PathBuf::from("/nonexistent/worker.toml"),
            outbox,
            engine,
            link: SessionLink::default(),
            name: Mutex::new(Some("Old".into())),
        };
        apply_name(&ctx, Some(String::new())).await;
        assert_eq!(*ctx.name.lock().unwrap(), None);
    }
}
