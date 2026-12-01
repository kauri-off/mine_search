use std::{
    future::Future,
    sync::{Arc, Once},
    time::Duration,
};

use chrono::{DateTime, Utc};
use diesel::{prelude::*, sql_query, sql_types::Bool};
use diesel_async::{AsyncConnection, RunQueryDsl};
use diesel_migrations::MigrationHarness;
use proto::worker::{
    Ack, Register, ScanResult, ServerCommand, ServerReport, SetName, WorkerMessage, scan_result,
    server_command::Cmd, worker_control_client::WorkerControlClient,
    worker_control_server::WorkerControlServer, worker_message::Kind,
};
use tokio::{
    net::TcpListener,
    sync::{broadcast::error::TryRecvError, mpsc},
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Streaming, transport::Server};

use super::WorkerService;
use crate::{
    auth,
    database::DatabaseWrapper,
    schema::{player_count_snapshots, processed_results, servers},
    state::AppState,
    test_database::TestDatabase,
};

const WORKER_ID: &str = "runtime-worker";
const WORKER_TOKEN: &str = "synthetic-runtime-worker-token";
const SERVER_IP: &str = "192.0.2.42";
const PLAYERS_ONLINE: i16 = 73;
const PLAYERS_MAX: i16 = 100;
const DEADLINE: Duration = Duration::from_secs(10);

async fn bounded<T>(operation: &str, action: impl Future<Output = T>) -> T {
    timeout(DEADLINE, action)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {operation}"))
}

struct Runtime {
    server: JoinHandle<Result<(), tonic::transport::Error>>,
    endpoint: String,
    state: Arc<AppState>,
    _database: Option<TestDatabase>,
}

impl Runtime {
    async fn start() -> Self {
        let database = TestDatabase::create();
        database
            .connect()
            .run_pending_migrations(crate::MIGRATIONS)
            .expect("migrate isolated runtime test database");
        Self::serve(Some(database)).await
    }

    async fn serve(database: Option<TestDatabase>) -> Self {
        let db = DatabaseWrapper::establish(
            database
                .as_ref()
                .map_or("postgresql://127.0.0.1:1/unused", TestDatabase::url),
        );
        static TOKEN: Once = Once::new();
        TOKEN.call_once(|| *auth::WORKER_TOKEN.lock().unwrap() = Some(WORKER_TOKEN.into()));
        let state = Arc::new(AppState {
            db: Arc::new(db),
            registry: Default::default(),
            events: Default::default(),
            watchtower: None,
        });
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let worker = WorkerControlServer::new(WorkerService {
            state: state.clone(),
        });
        let server = tokio::spawn(
            Server::builder()
                .add_service(worker)
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        Self {
            server,
            endpoint,
            state,
            _database: database,
        }
    }

    async fn session(&self, name: Option<&str>) -> Session {
        let mut client = bounded(
            "the worker TCP connection",
            WorkerControlClient::connect(self.endpoint.clone()),
        )
        .await
        .expect("connect to loopback worker service");
        let (outgoing, receiver) = mpsc::channel(8);
        let mut request = Request::new(ReceiverStream::new(receiver));
        request.metadata_mut().insert(
            "authorization",
            format!("Bearer {WORKER_TOKEN}").parse().unwrap(),
        );
        let incoming = bounded("the worker session response", client.session(request))
            .await
            .expect("start worker session")
            .into_inner();
        let mut session = Session { outgoing, incoming };
        session.register(name).await;
        session
    }

    async fn while_snapshot_writes_blocked(&self, action: impl Future<Output = ()> + Send) {
        let mut conn = self.state.db.conn().await.unwrap();
        bounded(
            "the gated snapshot write",
            conn.transaction::<_, diesel::result::Error, _>(async |conn| {
                sql_query("LOCK TABLE player_count_snapshots IN SHARE MODE")
                    .execute(conn)
                    .await?;
                action.await;
                Ok(())
            }),
        )
        .await
        .expect("hold snapshot table lock");
    }

    async fn wait_for_snapshot_write(&self) {
        let mut conn = self.state.db.conn().await.unwrap();
        bounded("the writer to reach the snapshot insert", async {
            loop {
                let waiting = diesel::select(diesel::dsl::sql::<Bool>(
                    "EXISTS (SELECT 1 FROM pg_locks WHERE relation = 'player_count_snapshots'::regclass
                        AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                        AND mode = 'RowExclusiveLock' AND NOT granted)",
                )).get_result::<bool>(&mut conn).await.unwrap();
                if waiting {
                    return;
                }
                sleep(Duration::from_millis(10)).await;
            }
        }).await;
    }

    async fn stored_result(&self, result_id: &str) -> StoredResult {
        bounded("the persisted worker result", async {
            let mut conn = self.state.db.conn().await.unwrap();
            StoredResult {
                server: servers::table
                    .filter(servers::ip.eq(SERVER_IP))
                    .select((
                        servers::id,
                        servers::players_online,
                        servers::players_max,
                        servers::updated_at,
                    ))
                    .first(&mut conn)
                    .await
                    .optional()
                    .unwrap(),
                snapshots: player_count_snapshots::table
                    .select((
                        player_count_snapshots::players_online,
                        player_count_snapshots::players_max,
                    ))
                    .order(player_count_snapshots::recorded_at)
                    .load(&mut conn)
                    .await
                    .unwrap(),
                claimed: diesel::select(diesel::dsl::exists(
                    processed_results::table.filter(processed_results::result_id.eq(result_id)),
                ))
                .get_result(&mut conn)
                .await
                .unwrap(),
            }
        })
        .await
    }

    async fn snapshot_guard(&self, statement: &str) {
        let mut conn = self.state.db.conn().await.unwrap();
        bounded(
            "the snapshot constraint change",
            sql_query(statement).execute(&mut conn),
        )
        .await
        .expect("change test snapshot constraint");
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.server.abort();
    }
}

struct Session {
    outgoing: mpsc::Sender<WorkerMessage>,
    incoming: Streaming<ServerCommand>,
}

impl Session {
    async fn send(&self, kind: Kind) {
        bounded(
            "a worker request",
            self.outgoing.send(WorkerMessage { kind: Some(kind) }),
        )
        .await
        .expect("send worker request");
    }

    async fn command(&mut self) -> Cmd {
        bounded("a worker command", self.incoming.message())
            .await
            .expect("read worker command")
            .expect("worker session ended")
            .cmd
            .expect("command kind missing")
    }

    async fn register(&mut self, name: Option<&str>) {
        self.send(Kind::Register(Register {
            worker_id: WORKER_ID.into(),
            name: name.map(str::to_owned),
            ..Default::default()
        }))
        .await;
        let cmd = self.command().await;
        assert!(
            matches!(cmd, Cmd::SetConfig(_)),
            "expected registration response, got {cmd:?}"
        );
    }

    async fn result(&self, result_id: &str) {
        self.send(Kind::Result(ScanResult {
            result_id: result_id.into(),
            outcome: Some(scan_result::Outcome::Discovered(ServerReport {
                ip: SERVER_IP.into(),
                port: 25565,
                version_name: "Runtime fixture".into(),
                description_json: r#"{"text":"Synthetic report"}"#.into(),
                players_online: PLAYERS_ONLINE.into(),
                players_max: PLAYERS_MAX.into(),
                ..Default::default()
            })),
        }))
        .await;
    }

    async fn ack(&mut self, result_id: &str) {
        assert_eq!(
            self.command().await,
            Cmd::Ack(Ack {
                result_id: result_id.into()
            })
        );
    }

    async fn finish(self) {
        let Self {
            outgoing,
            mut incoming,
        } = self;
        drop(outgoing);
        let command = bounded("worker session EOF", incoming.message())
            .await
            .expect("close worker session");
        assert_eq!(
            command, None,
            "unexpected command while closing worker session"
        );
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct StoredResult {
    server: Option<(i32, i16, i16, DateTime<Utc>)>,
    snapshots: Vec<(i16, i16)>,
    claimed: bool,
}

impl StoredResult {
    fn assert_committed(&self) -> i32 {
        let &(id, online, max, _) = self.server.as_ref().expect("server row committed");
        assert_eq!((online, max), (PLAYERS_ONLINE, PLAYERS_MAX));
        assert_eq!(self.snapshots, [(PLAYERS_ONLINE, PLAYERS_MAX)]);
        assert!(self.claimed, "result ID committed");
        id
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn runtime_result_persists_before_ack() {
    let runtime = Runtime::start().await;
    let mut worker = runtime.session(None).await;
    let result_id = "runtime-commit-before-ack";

    runtime
        .while_snapshot_writes_blocked(async {
            worker.result(result_id).await;
            runtime.wait_for_snapshot_write().await;
            worker.register(None).await;
            assert_eq!(
                runtime.stored_result(result_id).await,
                StoredResult::default()
            );
        })
        .await;

    worker.ack(result_id).await;
    runtime.stored_result(result_id).await.assert_committed();
    worker.finish().await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn runtime_lost_ack_replays_once() {
    let runtime = Runtime::start().await;
    let worker = runtime.session(None).await;
    let mut events = runtime.state.events.subscribe();
    let result_id = "runtime-lost-ack";

    runtime
        .while_snapshot_writes_blocked(async {
            worker.result(result_id).await;
            runtime.wait_for_snapshot_write().await;
            drop(worker);
        })
        .await;

    let event = bounded("the committed result event", events.recv())
        .await
        .unwrap();
    let original = runtime.stored_result(result_id).await;
    assert_eq!(event, original.assert_committed());

    let mut replacement = runtime.session(None).await;
    replacement.result(result_id).await;
    replacement.ack(result_id).await;
    assert_eq!(runtime.stored_result(result_id).await, original);
    replacement.finish().await;
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn runtime_failed_write_rolls_back_claim() {
    let runtime = Runtime::start().await;
    let worker = runtime.session(None).await;
    let mut events = runtime.state.events.subscribe();
    let result_id = "runtime-rollback";
    runtime.snapshot_guard(&format!("ALTER TABLE player_count_snapshots ADD CONSTRAINT runtime_reject_count CHECK (players_online <> {PLAYERS_ONLINE})")).await;

    runtime
        .while_snapshot_writes_blocked(async {
            worker.result(result_id).await;
            runtime.wait_for_snapshot_write().await;
        })
        .await;
    worker.finish().await;
    runtime
        .snapshot_guard("ALTER TABLE player_count_snapshots DROP CONSTRAINT runtime_reject_count")
        .await;
    assert_eq!(
        runtime.stored_result(result_id).await,
        StoredResult::default()
    );
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));

    let mut replacement = runtime.session(None).await;
    replacement.result(result_id).await;
    replacement.ack(result_id).await;
    let id = runtime.stored_result(result_id).await.assert_committed();
    assert_eq!(events.try_recv(), Ok(id));
    replacement.finish().await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn runtime_stale_disconnect_keeps_replacement_online() {
    let runtime = Runtime::start().await;
    let worker = runtime.session(None).await;
    let mut replacement = runtime.session(None).await;

    worker.finish().await;
    assert!(runtime.state.registry.get(WORKER_ID).await.unwrap().online);
    let name = Some("Replacement runtime worker".into());
    bounded(
        "a registry command to the replacement worker",
        runtime.state.registry.set_name(WORKER_ID, name.clone()),
    )
    .await
    .unwrap();
    let cmd = replacement.command().await;
    assert!(matches!(cmd, Cmd::SetName(actual) if actual.name == name));
    replacement.finish().await;
    assert!(!runtime.state.registry.get(WORKER_ID).await.unwrap().online);
}

#[tokio::test]
async fn runtime_offline_rename_reaches_reconnecting_worker() {
    assert_name_replay(Some("Offline rename")).await;
}

#[tokio::test]
async fn runtime_offline_clear_reaches_reconnecting_worker() {
    assert_name_replay(None).await;
}

#[tokio::test]
async fn runtime_unpinned_reconnect_uses_reported_name() {
    let runtime = Runtime::serve(None).await;
    let registry = &runtime.state.registry;
    for name in [Some("First reported name"), Some("New reported name"), None] {
        let worker = runtime.session(name).await;
        assert_eq!(registry.get(WORKER_ID).await.unwrap().name.as_deref(), name);
        worker.finish().await;
    }
}

async fn assert_name_replay(pinned_name: Option<&str>) {
    let runtime = Runtime::serve(None).await;
    let registry = &runtime.state.registry;
    let worker = runtime.session(Some("Worker-reported name")).await;
    assert_eq!(
        registry.get(WORKER_ID).await.unwrap().name.as_deref(),
        Some("Worker-reported name")
    );
    worker.finish().await;
    assert!(!registry.get(WORKER_ID).await.unwrap().online);

    let name = pinned_name.map(str::to_owned);
    registry.set_name(WORKER_ID, name.clone()).await.unwrap();
    assert_eq!(registry.get(WORKER_ID).await.unwrap().name, name);

    let mut replacement = runtime.session(Some("Worker-reported name")).await;
    assert_eq!(registry.get(WORKER_ID).await.unwrap().name, name);

    let live_name = Some("Live rename".into());
    bounded(
        "a live rename on the replacement worker",
        registry.set_name(WORKER_ID, live_name.clone()),
    )
    .await
    .unwrap();
    assert_eq!(replacement.command().await, Cmd::SetName(SetName { name }));
    assert_eq!(
        replacement.command().await,
        Cmd::SetName(SetName {
            name: live_name.clone()
        })
    );
    assert_eq!(registry.get(WORKER_ID).await.unwrap().name, live_name);
    replacement.finish().await;
}
