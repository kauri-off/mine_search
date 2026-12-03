use std::{
    convert::Infallible,
    future::pending,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};

use anyhow::anyhow;
use proto::worker::{
    ADVANCED_PROBE_VERSION, AdvancedProbeFailure, AdvancedProbeResult, AdvancedProbeTask, Control,
    Heartbeat, ProbePermissionsCompleted, RefreshProbePermissionsTask, Register, ServerCommand,
    WorkerMessage, WorkerMetrics, advanced_probe_result, server_command,
    worker_control_client::WorkerControlClient, worker_message,
};
use tokio::{
    sync::{Mutex as AsyncMutex, Semaphore, mpsc},
    task::JoinSet,
    time::{Instant, sleep_until},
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
    advanced::{self, ProbeProfiles},
    config::WorkerConfig,
    config_store,
    engine::{Engine, RuntimeConfig},
    outbox::Outbox,
};

const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const RESEND_AFTER: Duration = Duration::from_secs(60);
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(5);
const CONFIG_RETRY_DELAY: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(20);
const TCP_KEEPALIVE: Duration = Duration::from_secs(60);
const MAX_ON_DEMAND_PROBES: usize = 256;
const REPLAY_BATCH: usize = 256;
const REPLAY_BATCH_GAP: Duration = Duration::from_millis(250);

pub struct SessionContext {
    pub cfg: WorkerConfig,
    pub worker_id: String,
    pub config_path: PathBuf,
    pub config_write_pending: Arc<AsyncMutex<bool>>,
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
                advanced_probe_version: ADVANCED_PROBE_VERSION,
                supports_permission_refresh: true,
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
    let mut config_retry_at = ctx
        .config_write_pending
        .lock()
        .await
        .then(|| Instant::now() + CONFIG_RETRY_DELAY);

    loop {
        let cmd = tokio::select! {
            _ = msg_tx.closed() => {
                return Err(anyhow!("session outbound channel closed by backend"));
            }
            msg = inbound.message() => match msg? {
                Some(cmd) => cmd,
                None => return Err(anyhow!("session stream closed by backend")),
            },
            _ = async {
                match config_retry_at {
                    Some(deadline) => sleep_until(deadline).await,
                    None => pending().await,
                }
            } => {
                config_retry_at = write_config(ctx, None).await;
                continue;
            }
        };
        while cmd_tasks.try_join_next().is_some() {}
        handle_command(
            ctx,
            cmd,
            &msg_tx,
            &limiter,
            &mut cmd_tasks,
            &mut config_retry_at,
        )
        .await;
    }
}

async fn handle_command(
    ctx: &SessionContext,
    cmd: ServerCommand,
    msg_tx: &mpsc::Sender<WorkerMessage>,
    limiter: &Arc<Semaphore>,
    cmd_tasks: &mut JoinSet<()>,
    config_retry_at: &mut Option<Instant>,
) {
    match cmd.cmd {
        Some(server_command::Cmd::SetConfig(c)) => {
            *config_retry_at = write_config(ctx, Some(proto_to_runtime(&c))).await;
        }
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
        Some(server_command::Cmd::AdvancedProbe(task)) => {
            run_advanced(ctx, msg_tx, limiter, cmd_tasks, task, None).await;
        }
        Some(server_command::Cmd::RefreshProbePermissions(RefreshProbePermissionsTask {
            target: Some(task),
            names,
        })) => {
            run_advanced(ctx, msg_tx, limiter, cmd_tasks, task, Some(&names)).await;
        }
        Some(server_command::Cmd::RefreshProbePermissions(_)) => {}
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

async fn run_advanced(
    ctx: &SessionContext,
    msg_tx: &mpsc::Sender<WorkerMessage>,
    limiter: &Arc<Semaphore>,
    cmd_tasks: &mut JoinSet<()>,
    task: AdvancedProbeTask,
    names: Option<&[String]>,
) {
    use advanced_probe_result::Result;

    let permissions_only = names.is_some();
    let profiles = names.map_or(ProbeProfiles::ALL, ProbeProfiles::from_names);
    if profiles.is_empty() {
        let result = Result::Permissions(ProbePermissionsCompleted::default());
        let _ = msg_tx.send(advanced_reply(task.request_id, result)).await;
        return;
    }
    let Ok(permit) = limiter.clone().try_acquire_owned() else {
        let result = Result::Failure(AdvancedProbeFailure::Busy as i32);
        let _ = msg_tx.send(advanced_reply(task.request_id, result)).await;
        return;
    };
    let engine = ctx.engine.clone();
    let msg_tx = msg_tx.clone();
    cmd_tasks.spawn(async move {
        let _permit = permit;
        let result = match advanced::check(&engine, &task.ip, task.port, profiles).await {
            Ok(completed) if permissions_only => Result::Permissions(ProbePermissionsCompleted {
                known_profile: completed.known_profile,
                fresh_profile: completed.fresh_profile,
            }),
            Ok(completed) => Result::Completed(completed),
            Err(failure) => Result::Failure(failure as i32),
        };
        let _ = msg_tx.send(advanced_reply(task.request_id, result)).await;
    });
}

fn advanced_reply(request_id: String, result: advanced_probe_result::Result) -> WorkerMessage {
    WorkerMessage {
        kind: Some(worker_message::Kind::AdvancedResult(AdvancedProbeResult {
            request_id,
            result: Some(result),
        })),
    }
}

async fn write_config(ctx: &SessionContext, requested: Option<RuntimeConfig>) -> Option<Instant> {
    let mut pending = ctx.config_write_pending.clone().lock_owned().await;
    let live = ctx.engine.config();
    let received_config = requested.is_some();
    let runtime = match requested {
        Some(next) if next != live => {
            *pending = true;
            ctx.engine.set_config(next.clone());
            next
        }
        _ => live,
    };
    if received_config {
        ctx.link.mark_ready();
    }
    if !*pending {
        return None;
    }
    let path = ctx.config_path.clone();
    let persisted = runtime_to_proto(&runtime);
    run_blocking(move || {
        *pending = !config_store::persist_config(&path, &persisted);
        *pending
    })
    .await
    .unwrap_or(true)
    .then(|| Instant::now() + CONFIG_RETRY_DELAY)
}

async fn apply_name(ctx: &SessionContext, name: Option<String>) {
    let name = name.filter(|n| !n.is_empty());
    *ctx.name.lock().unwrap_or_else(PoisonError::into_inner) = name.clone();
    let path = ctx.config_path.clone();
    let writer = ctx.config_write_pending.clone().lock_owned().await;
    let _ = run_blocking(move || {
        let _writer = writer;
        config_store::persist_name(&path, name.as_deref());
    })
    .await;
}

async fn run_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let mut jobs = JoinSet::new();
    jobs.spawn_blocking(work);
    match jobs.join_next().await? {
        Ok(result) => Some(result),
        Err(e) => {
            warn!("config persistence task failed: {e}");
            None
        }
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
    use crate::engine::tests::{rc, test_engine, watch_config};
    use proto::worker::{
        Ack, FetchUpdateTargetsRequest, FetchUpdateTargetsResponse, ScanResult, ServerOffline,
        scan_result,
        worker_control_server::{WorkerControl, WorkerControlServer},
    };
    use std::{fs, net::SocketAddr, path::Path, pin::Pin};
    use tokio::{
        net::TcpListener,
        task::yield_now,
        time::{advance, timeout},
    };
    use tokio_stream::{Stream, wrappers::TcpListenerStream};
    use tonic::{Request, Response, Status, Streaming, transport::Server};

    type Commands = mpsc::Sender<Result<ServerCommand, Status>>;
    type MockSession = (SocketAddr, Streaming<WorkerMessage>, Commands);
    type UpdateRequest = (SocketAddr, FetchUpdateTargetsRequest);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("worker-runtime-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct MockBackend {
        sessions: mpsc::Sender<MockSession>,
        update_requests: Option<mpsc::Sender<UpdateRequest>>,
    }

    #[tonic::async_trait]
    impl WorkerControl for MockBackend {
        type SessionStream = ReceiverStream<Result<ServerCommand, Status>>;
        type FetchUpdateTargetsStream =
            Pin<Box<dyn Stream<Item = Result<FetchUpdateTargetsResponse, Status>> + Send>>;

        async fn session(
            &self,
            request: Request<Streaming<WorkerMessage>>,
        ) -> Result<Response<Self::SessionStream>, Status> {
            let (commands, responses) = mpsc::channel(16);
            let peer = request.remote_addr().unwrap();
            self.sessions
                .send((peer, request.into_inner(), commands))
                .await
                .map_err(|_| Status::unavailable("mock backend stopped"))?;
            Ok(Response::new(ReceiverStream::new(responses)))
        }

        async fn fetch_update_targets(
            &self,
            request: Request<FetchUpdateTargetsRequest>,
        ) -> Result<Response<Self::FetchUpdateTargetsStream>, Status> {
            let tx = self
                .update_requests
                .as_ref()
                .ok_or_else(|| Status::unimplemented("not used"))?;
            tx.send((request.remote_addr().unwrap(), request.into_inner()))
                .await
                .map_err(|_| Status::unavailable("mock backend stopped"))?;
            Ok(Response::new(Box::pin(tokio_stream::empty())))
        }
    }

    fn result(id: &str) -> WorkerMessage {
        WorkerMessage {
            kind: Some(worker_message::Kind::Result(ScanResult {
                outcome: Some(scan_result::Outcome::Offline(ServerOffline {
                    ip: "192.0.2.1".into(),
                    port: Some(25565),
                })),
                result_id: id.into(),
            })),
        }
    }

    fn worker_config(url: String) -> WorkerConfig {
        toml::from_str::<WorkerConfig>(&format!("backend_url = \"{url}\"")).unwrap()
    }

    fn runtime_context(cfg: WorkerConfig, config_path: &Path, outbox: Outbox) -> SessionContext {
        let worker_id = "w1";
        let (sink, targets, link) = new_parts(worker_id, outbox.clone());
        let engine = Engine::new(
            sink,
            targets,
            rc(false, 0),
            ExclusionSource::default(),
            Exclusions::default(),
        );
        SessionContext {
            cfg,
            worker_id: worker_id.into(),
            config_path: config_path.into(),
            config_write_pending: Default::default(),
            outbox,
            engine,
            link,
            name: Mutex::new(Some("Renamed".into())),
        }
    }

    fn update_context(dir: &TempDir, enabled: bool) -> SessionContext {
        let outbox = Outbox::open(dir.0.join("outbox.log")).unwrap();
        let ctx = runtime_context(
            worker_config("http://127.0.0.1:0".into()),
            &dir.0.join("worker.toml"),
            outbox,
        );
        let mut cfg = rc(enabled, 0);
        cfg.search_module = true;
        cfg.update_interval_secs = 2;
        ctx.engine.set_config(cfg);
        ctx
    }

    fn open_update_transport(ctx: &SessionContext) -> mpsc::Receiver<WorkerMessage> {
        let channel = Channel::from_static("http://127.0.0.1:0").connect_lazy();
        let client =
            WorkerControlClient::with_interceptor(channel, AuthInterceptor { token: None });
        let (tx, rx) = mpsc::channel(16);
        ctx.link.set(tx, client);
        rx
    }

    #[tokio::test(start_paused = true)]
    async fn updater_starts_with_an_already_ready_session() {
        let dir = TempDir::new();
        let ctx = update_context(&dir, true);
        let _backend = open_update_transport(&ctx);
        ctx.link.mark_ready();

        ctx.engine.start();
        yield_now().await;
        assert!(!ctx.engine.searching());
        ctx.engine.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn updater_waits_for_delayed_session_readiness() {
        let dir = TempDir::new();
        let ctx = update_context(&dir, true);
        ctx.engine.start();
        yield_now().await;
        advance(Duration::from_secs(2)).await;
        assert!(ctx.engine.searching());

        let _backend = open_update_transport(&ctx);
        advance(Duration::from_secs(2)).await;
        assert!(ctx.engine.searching());
        ctx.link.mark_ready();

        yield_now().await;
        assert!(!ctx.engine.searching());
        ctx.engine.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn updater_waits_while_updates_are_disabled_at_startup() {
        let dir = TempDir::new();
        let ctx = update_context(&dir, false);
        let _backend = open_update_transport(&ctx);
        ctx.link.mark_ready();
        ctx.engine.start();
        yield_now().await;
        advance(Duration::from_secs(3)).await;
        assert!(ctx.engine.searching());

        let mut cfg = ctx.engine.config();
        cfg.update_module = true;
        ctx.engine.set_config(cfg);
        yield_now().await;
        assert!(!ctx.engine.searching());
        ctx.engine.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn updater_keeps_disconnected_backoff_after_the_initial_cycle() {
        let dir = TempDir::new();
        let ctx = update_context(&dir, true);
        let _backend = open_update_transport(&ctx);
        ctx.link.mark_ready();
        ctx.engine.start();
        yield_now().await;
        assert!(!ctx.engine.searching());

        ctx.engine.abort_update();
        yield_now().await;
        assert!(ctx.engine.searching());
        ctx.link.clear();
        yield_now().await;
        advance(Duration::from_millis(2100)).await;
        yield_now().await;
        assert!(ctx.engine.searching());

        let _replacement = open_update_transport(&ctx);
        ctx.link.mark_ready();
        advance(Duration::from_secs(9)).await;
        yield_now().await;
        assert!(ctx.engine.searching());

        advance(Duration::from_millis(1100)).await;
        yield_now().await;
        assert!(!ctx.engine.searching());
        ctx.engine.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn updater_keeps_startup_gate_after_manual_trigger_loses_session() {
        let dir = TempDir::new();
        let ctx = update_context(&dir, true);
        let _backend = open_update_transport(&ctx);
        ctx.engine.start();
        yield_now().await;

        ctx.link.mark_ready();
        ctx.engine.trigger_update();
        ctx.link.clear();
        yield_now().await;
        advance(Duration::from_secs(1)).await;
        assert!(ctx.engine.searching());

        let _replacement = open_update_transport(&ctx);
        ctx.link.mark_ready();
        yield_now().await;
        assert!(!ctx.engine.searching());
        ctx.engine.stop().await;
    }

    async fn send_command(commands: &Commands, cmd: server_command::Cmd) {
        commands
            .send(Ok(ServerCommand { cmd: Some(cmd) }))
            .await
            .unwrap();
    }

    async fn send_config(commands: &Commands, cfg: &RuntimeConfig) {
        send_command(
            commands,
            server_command::Cmd::SetConfig(runtime_to_proto(cfg)),
        )
        .await;
    }

    async fn assert_no_target_requests(requests: &mut mpsc::Receiver<UpdateRequest>) {
        tokio::time::resume();
        let request = timeout(Duration::from_millis(100), requests.recv()).await;
        tokio::time::pause();
        assert!(request.is_err(), "unexpected target request: {request:?}");
    }

    async fn expect_searching(engine: &Engine, searching: bool) {
        while engine.searching() != searching {
            yield_now().await;
        }
    }

    async fn connect_runtime(
        ctx: &Arc<SessionContext>,
        sessions: &mut mpsc::Receiver<MockSession>,
    ) -> (
        tokio::task::JoinHandle<anyhow::Result<Infallible>>,
        MockSession,
    ) {
        let ctx = ctx.clone();
        let session = tokio::spawn(async move { run(&ctx).await });
        let (peer, mut inbound, commands) = sessions.recv().await.unwrap();
        assert!(matches!(
            inbound.message().await.unwrap().unwrap().kind,
            Some(worker_message::Kind::Register(_))
        ));
        (session, (peer, inbound, commands))
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_update_uses_replacement_readiness_and_current_config() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (session_tx, mut session_rx) = mpsc::channel(1);
        let (update_tx, mut update_rx) = mpsc::channel(4);
        let backend = tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(MockBackend {
                    sessions: session_tx,
                    update_requests: Some(update_tx),
                }))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );

        let dir = TempDir::new();
        let config_path = dir.0.join("worker.toml");
        fs::write(
            &config_path,
            format!("[worker]\nbackend_url = \"http://{addr}\"\n"),
        )
        .unwrap();
        let ctx = Arc::new(runtime_context(
            worker_config(format!("http://{addr}")),
            &config_path,
            Outbox::open(dir.0.join("outbox.log")).unwrap(),
        ));
        let mut ready = ctx.engine.targets.ready_client();
        let mut live = watch_config(&ctx.engine);
        ctx.engine.start();

        let exercise = async {
            let (session, (first_peer, _inbound, commands)) =
                connect_runtime(&ctx, &mut session_rx).await;
            let mut cfg = rc(true, 0);
            cfg.search_module = true;
            cfg.update_filter.query = Some("original".into());
            send_config(&commands, &cfg).await;
            ready.wait_for(Option::is_some).await.unwrap();
            expect_searching(&ctx.engine, false).await;

            let paused_at = Instant::now();
            commands
                .send(Err(Status::unavailable("mock backend disconnected")))
                .await
                .unwrap();
            session
                .await
                .unwrap()
                .expect_err("session should end on disconnect");
            expect_searching(&ctx.engine, true).await;
            assert_eq!(Instant::now(), paused_at);

            let (session, (replacement_peer, _replacement_inbound, commands)) =
                connect_runtime(&ctx, &mut session_rx).await;
            assert_ne!(replacement_peer, first_peer);
            assert!(!ctx.engine.targets.is_ready());
            advance(Duration::from_secs(21)).await;
            assert_no_target_requests(&mut update_rx).await;

            cfg.update_module = false;
            cfg.update_filter.query = Some("replacement".into());
            send_config(&commands, &cfg).await;
            ready.wait_for(Option::is_some).await.unwrap();
            advance(Duration::from_secs(21)).await;
            assert_no_target_requests(&mut update_rx).await;
            assert!(ctx.engine.searching());

            cfg.update_module = true;
            send_config(&commands, &cfg).await;
            expect_searching(&ctx.engine, false).await;
            cfg.update_module = false;
            send_config(&commands, &cfg).await;
            live.wait_for(|live| live == &cfg).await.unwrap();
            advance(Duration::from_secs(21)).await;
            expect_searching(&ctx.engine, true).await;
            assert_no_target_requests(&mut update_rx).await;

            send_command(
                &commands,
                server_command::Cmd::Control(Control::TriggerUpdate.into()),
            )
            .await;
            expect_searching(&ctx.engine, false).await;
            cfg.update_filter.query = Some("retuned during pause".into());
            send_config(&commands, &cfg).await;
            live.wait_for(|live| live == &cfg).await.unwrap();
            advance(Duration::from_secs(21)).await;
            let (peer, request) = update_rx.recv().await.unwrap();
            assert_eq!(peer, replacement_peer);
            assert_eq!(request.worker_id, ctx.worker_id);
            assert_eq!(request.filter, Some(cfg.update_filter));
            expect_searching(&ctx.engine, true).await;
            assert!(ctx.engine.last_update_unix.load(Ordering::Relaxed) > 0);
            assert_no_target_requests(&mut update_rx).await;

            commands
                .send(Err(Status::unavailable("mock backend disconnected")))
                .await
                .unwrap();
            session
                .await
                .unwrap()
                .expect_err("session should end on disconnect");
        };

        tokio::select! {
            _ = exercise => {}
            _ = async {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while std::time::Instant::now() < deadline {
                    yield_now().await;
                }
            } => panic!("loopback update exercise did not finish"),
        }

        ctx.engine.stop().await;
        backend.abort();
        assert!(backend.await.unwrap_err().is_cancelled());
    }

    async fn run_runtime_session(
        ctx: &SessionContext,
        sessions: &mut mpsc::Receiver<MockSession>,
        expected_interval: u32,
        expected_result: &WorkerMessage,
        replies: impl IntoIterator<Item = server_command::Cmd>,
    ) {
        let backend = async {
            let (_, mut inbound, commands) = sessions.recv().await.expect("mock backend stopped");
            let first = inbound.message().await.unwrap().expect("missing register");
            let Some(worker_message::Kind::Register(reg)) = first.kind else {
                panic!("register must be the first message");
            };
            assert_eq!(reg.worker_id, ctx.worker_id);
            assert_eq!(reg.name.as_deref(), Some("Renamed"));
            let config = reg.config.unwrap();
            assert_eq!(config.update_interval_secs, expected_interval);
            assert_eq!(config.threads, 0);
            assert!(!config.search_module && !config.update_module);

            loop {
                let msg = inbound.message().await.unwrap().expect("missing replay");
                if !matches!(msg.kind, Some(worker_message::Kind::Heartbeat(_))) {
                    assert_eq!(&msg, expected_result);
                    break;
                }
            }

            for cmd in replies {
                commands
                    .send(Ok(ServerCommand { cmd: Some(cmd) }))
                    .await
                    .unwrap();
            }
            commands
                .send(Err(Status::unavailable("mock backend disconnected")))
                .await
                .unwrap();
            inbound
        };

        let (outcome, _inbound) = timeout(Duration::from_secs(5), async {
            tokio::join!(run(ctx), backend)
        })
        .await
        .expect("worker and mock backend did not finish the session");
        outcome.expect_err("session should end after the backend disconnects");
        assert!(!ctx.link.connected());
    }

    #[tokio::test]
    async fn runtime_replays_unacked_result_after_reopen_and_applies_matching_ack() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (session_tx, mut session_rx) = mpsc::channel(1);
        let backend = tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(MockBackend {
                    sessions: session_tx,
                    update_requests: None,
                }))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );

        let dir = TempDir::new();
        let log = dir.0.join("outbox.log");
        let config_path = dir.0.join("worker.toml");
        fs::write(
            &config_path,
            format!("[worker]\nbackend_url = \"http://{addr}\"\n"),
        )
        .unwrap();
        let cfg = worker_config(format!("http://{addr}"));
        let pending = result("pending");
        let outbox = Outbox::open(&log).unwrap();
        outbox.add("pending", pending.clone()).await;
        let ctx = runtime_context(cfg.clone(), &config_path, outbox);

        run_runtime_session(
            &ctx,
            &mut session_rx,
            cfg.update_interval_secs,
            &pending,
            [],
        )
        .await;
        assert_eq!(ctx.outbox.stats().pending, 1);
        drop(ctx);

        let reopened = Outbox::open(&log).unwrap();
        assert_eq!(reopened.stats().pending, 1);
        assert_eq!(reopened.message("pending").as_deref(), Some(&pending));

        let original_interval = cfg.update_interval_secs;
        let ctx = runtime_context(cfg, &config_path, reopened);
        let mut retuned = rc(false, 0);
        retuned.update_interval_secs = 1234;
        run_runtime_session(
            &ctx,
            &mut session_rx,
            original_interval,
            &pending,
            [
                server_command::Cmd::Ack(Ack {
                    result_id: "unrelated".into(),
                }),
                server_command::Cmd::SetConfig(runtime_to_proto(&retuned)),
            ],
        )
        .await;
        assert_eq!(ctx.outbox.stats().pending, 1);
        assert_eq!(ctx.outbox.message("pending").as_deref(), Some(&pending));

        run_runtime_session(
            &ctx,
            &mut session_rx,
            retuned.update_interval_secs,
            &pending,
            [server_command::Cmd::Ack(Ack {
                result_id: "pending".into(),
            })],
        )
        .await;
        assert_eq!(ctx.outbox.stats().pending, 0);
        drop(ctx);
        assert_eq!(Outbox::open(&log).unwrap().stats().pending, 0);

        backend.abort();
        assert!(backend.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn runtime_retries_latest_config_on_the_same_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (session_tx, mut session_rx) = mpsc::channel(1);
        let backend = tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(MockBackend {
                    sessions: session_tx,
                    update_requests: None,
                }))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );

        let dir = TempDir::new();
        let config_path = dir.0.join("worker.toml");
        let parked_config = dir.0.join("parked.toml");
        fs::write(
            &config_path,
            format!("[worker]\nbackend_url = \"http://{addr}\"\ntoken = \"synthetic\"\n"),
        )
        .unwrap();
        let read_config = || {
            let disk: crate::config::Config =
                toml::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
            disk.worker.unwrap()
        };
        let outbox = Outbox::open(dir.0.join("outbox.log")).unwrap();
        outbox.add("barrier", result("barrier")).await;
        let ctx = runtime_context(read_config(), &config_path, outbox);
        let mut live = watch_config(&ctx.engine);

        let exercise = async {
            let (_, mut inbound, commands) = session_rx.recv().await.unwrap();
            assert!(matches!(
                inbound.message().await.unwrap().unwrap().kind,
                Some(worker_message::Kind::Register(_))
            ));
            assert!(!ctx.engine.targets.is_ready());
            fs::rename(&config_path, &parked_config).unwrap();

            let mut older = rc(false, 0);
            older.update_interval_secs = 900;
            let mut latest = older.clone();
            latest.update_interval_secs = 1234;
            latest.update_concurrency = u32::MAX;
            for config in [older, latest.clone()] {
                commands
                    .send(Ok(ServerCommand {
                        cmd: Some(server_command::Cmd::SetConfig(runtime_to_proto(&config))),
                    }))
                    .await
                    .unwrap();
                live.changed().await.unwrap();
                assert_eq!(*live.borrow_and_update(), config.normalized());
            }
            let latest = latest.normalized();
            commands
                .send(Ok(ServerCommand {
                    cmd: Some(server_command::Cmd::Ack(Ack {
                        result_id: "barrier".into(),
                    })),
                }))
                .await
                .unwrap();
            while ctx.outbox.stats().pending != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!config_path.exists());

            fs::rename(&parked_config, &config_path).unwrap();
            loop {
                let disk = read_config();
                if disk.update_interval_secs != 600 {
                    assert_eq!(disk.token.as_deref(), Some("synthetic"));
                    assert_eq!(disk.update_concurrency, latest.update_concurrency);
                    assert_eq!(RuntimeConfig::from(&disk), latest);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(ctx.link.connected());
            assert!(ctx.engine.targets.is_ready());
            assert!(!live.has_changed().unwrap());
            commands
                .send(Err(Status::unavailable("mock backend disconnected")))
                .await
                .unwrap();
            inbound
        };
        let (outcome, _inbound) = timeout(Duration::from_secs(12), async {
            tokio::join!(run(&ctx), exercise)
        })
        .await
        .expect("worker did not persist the latest config on the open session");
        outcome.expect_err("session should end after the backend disconnects");
        assert!(!ctx.link.connected());
        assert!(!ctx.engine.targets.is_ready());

        backend.abort();
        assert!(backend.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn runtime_retries_config_persistence_after_reconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (session_tx, mut session_rx) = mpsc::channel(1);
        let backend = tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(MockBackend {
                    sessions: session_tx,
                    update_requests: None,
                }))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );

        let dir = TempDir::new();
        let config_path = dir.0.join("worker.toml");
        let parked_config = dir.0.join("parked.toml");
        fs::write(
            &config_path,
            format!("[worker]\nbackend_url = \"http://{addr}\"\nupdate_interval_secs = 600\n"),
        )
        .unwrap();
        let read_config = || {
            let disk: crate::config::Config =
                toml::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
            disk.worker.unwrap()
        };
        let pending = result("pending");
        let outbox = Outbox::open(dir.0.join("outbox.log")).unwrap();
        outbox.add("pending", pending.clone()).await;
        let ctx = runtime_context(read_config(), &config_path, outbox);
        let mut live = watch_config(&ctx.engine);

        let mut retuned = rc(false, 0);
        retuned.update_interval_secs = 900;
        let first = server_command::Cmd::SetConfig(runtime_to_proto(&retuned));
        retuned.update_interval_secs = 1234;
        let latest = server_command::Cmd::SetConfig(runtime_to_proto(&retuned));
        fs::rename(&config_path, &parked_config).unwrap();
        run_runtime_session(
            &ctx,
            &mut session_rx,
            600,
            &pending,
            [first, latest.clone()],
        )
        .await;
        assert!(live.has_changed().unwrap());
        assert_eq!(*live.borrow_and_update(), retuned);
        assert!(!config_path.exists());
        fs::rename(&parked_config, &config_path).unwrap();
        tokio::time::sleep(CONFIG_RETRY_DELAY + Duration::from_millis(100)).await;
        assert_eq!(read_config().update_interval_secs, 600);

        run_runtime_session(
            &ctx,
            &mut session_rx,
            1234,
            &pending,
            [
                latest,
                server_command::Cmd::Ack(Ack {
                    result_id: "pending".into(),
                }),
            ],
        )
        .await;
        assert_eq!(ctx.outbox.stats().pending, 0);
        assert!(!live.has_changed().unwrap());
        drop(ctx);
        let restarted = RuntimeConfig::from(&read_config());
        assert_eq!(restarted.update_interval_secs, 1234, "reloaded interval");
        assert_eq!(restarted, retuned);

        backend.abort();
        assert!(backend.await.unwrap_err().is_cancelled());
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
            config_write_pending: Default::default(),
            outbox,
            engine,
            link: SessionLink::default(),
            name: Mutex::new(Some("Old".into())),
        };
        apply_name(&ctx, Some(String::new())).await;
        assert_eq!(*ctx.name.lock().unwrap(), None);
    }
}
