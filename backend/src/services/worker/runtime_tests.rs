use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Once},
    time::Duration,
};

use chrono::Utc;
use diesel::{prelude::*, sql_query};
use diesel_async::{RunQueryDsl, SimpleAsyncConnection};
use futures::poll;
use proto::api::{
    AdvancedLoginOutcome, AdvancedPingRequest, AdvancedWhitelistEvidence, Empty, GetWorkerRequest,
    OverwriteServerRequest, PingServerRequest, PlayerListRequest, PlayerSearchRequest,
    PlayerStatus, RefreshProbePermissionsRequest, ServerDeleteRequest, ServerInfoRequest,
    ServerSummaryRequest, SetWorkerNameRequest, UpdatePlayerRequest, UpdateWorkerConfigRequest,
    api_client::ApiClient, api_server::ApiServer,
};
use proto::worker::{
    ADVANCED_PROBE_VERSION, Ack, AdvancedProbeAttempt, AdvancedProbeCompleted,
    AdvancedProbeFailure, AdvancedProbeOutcome, AdvancedProbeResult, AdvancedProbeTask,
    ProbePermissionsCompleted, RefreshProbePermissionsTask, Register, ScanResult, ServerCommand,
    ServerReport, SetName, WorkerConfig, WorkerMessage, advanced_probe_result, scan_result,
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
use tonic::{Code, Request, Streaming, transport::Server};
use worker::probe_profiles::{SYNTHETIC_PROFILES, SyntheticProfile};

use super::WorkerService;
use crate::{
    auth,
    database::DatabaseWrapper,
    events::ServerEventKind,
    registry::WorkerRegistry,
    schema::{player_count_snapshots, processed_results, servers},
    services::api::ApiService,
    state::AppState,
    test_database::TestDatabase,
};

const WORKER_ID: &str = "runtime-worker";
const WORKER_TOKEN: &str = "synthetic-runtime-worker-token";
const SERVER_IP: &str = "192.0.2.42";
fn worker_registration(config: Option<WorkerConfig>, advanced_probe_version: u32) -> Register {
    Register {
        worker_id: WORKER_ID.into(),
        config,
        advanced_probe_version,
        ..Default::default()
    }
}

const PLAYERS_ONLINE: i32 = 73;
const PLAYERS_MAX: i32 = 100;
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
        let mut runtime = Self::at(database.path()).await;
        runtime._database = Some(database);
        runtime
    }

    async fn at(database_url: &str) -> Self {
        let db = Arc::new(DatabaseWrapper::establish(database_url));
        static TOKEN: Once = Once::new();
        TOKEN.call_once(|| *auth::WORKER_TOKEN.lock().unwrap() = Some(WORKER_TOKEN.into()));
        let state = Arc::new(AppState {
            registry: Arc::new(WorkerRegistry::new(db.clone())),
            db,
            events: Default::default(),
        });
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let worker = WorkerControlServer::new(WorkerService {
            state: state.clone(),
        });
        let api = ApiServer::new(ApiService {
            state: state.clone(),
        });
        let server = tokio::spawn(
            Server::builder()
                .add_service(api)
                .add_service(worker)
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        Self {
            server,
            endpoint,
            state,
            _database: None,
        }
    }

    async fn session(&self, name: Option<&str>) -> Session {
        let mut session = self.open_session().await;
        session.register(name).await;
        session
    }

    async fn open_session(&self) -> Session {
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
        Session { outgoing, incoming }
    }

    async fn while_writes_blocked(&self, action: impl Future<Output = ()>) {
        let mut conn = self.state.db.conn().await.unwrap();
        conn.batch_execute("BEGIN IMMEDIATE").await.unwrap();
        bounded("the gated write", action).await;
        conn.batch_execute("ROLLBACK").await.unwrap();
    }

    async fn wait_for_write(&self) {
        bounded("the writer to acquire its database connection", async {
            loop {
                let status = self.state.db.pool.status();
                if status.size > status.available + 1 {
                    return;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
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

    async fn execute_ddl(&self, statement: &str) {
        let mut conn = self.state.db.conn().await.unwrap();
        bounded(
            "the test schema change",
            sql_query(statement).execute(&mut conn),
        )
        .await
        .expect("change the test schema");
    }
}

fn api_request<T>(body: T) -> Request<T> {
    let now = Utc::now().timestamp() as usize;
    let token = auth::jwt_encode(&auth::Claims {
        exp: now + 300,
        iat: now,
    })
    .unwrap();
    let mut request = Request::new(body);
    request.set_timeout(DEADLINE);
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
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
        self.report_settings(name, WorkerConfig::default()).await;
        assert!(matches!(self.command().await, Cmd::SetConfig(_)));
    }

    async fn report_settings(&self, name: Option<&str>, config: WorkerConfig) {
        self.send(Kind::Register(Register {
            worker_id: WORKER_ID.into(),
            name: name.map(str::to_owned),
            config: Some(config),
            ..Default::default()
        }))
        .await;
    }

    async fn result(&self, result_id: &str) {
        self.send(Kind::Result(ScanResult {
            result_id: result_id.into(),
            outcome: Some(scan_result::Outcome::Discovered(ServerReport {
                ip: SERVER_IP.into(),
                port: 25565,
                version_name: "Runtime fixture".into(),
                description_json: r#"{"text":"Synthetic report"}"#.into(),
                players_online: PLAYERS_ONLINE,
                players_max: PLAYERS_MAX,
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

#[tokio::test]
async fn runtime_offline_worker_edits_survive_backend_replacement() {
    let database = TestDatabase::create();
    let bootstrap = WorkerConfig {
        update_interval_secs: 603,
        ..Default::default()
    };
    let desired = WorkerConfig {
        update_interval_secs: 604,
        update_filter: Some(proto::worker::ServerFilter {
            checked: Some(false),
            ..Default::default()
        }),
        ..bootstrap.clone()
    };
    let name = Some("Offline rename".to_owned());
    let first = Runtime::at(database.path()).await;
    let mut worker = first.open_session().await;
    worker
        .report_settings(Some("Local name"), bootstrap.clone())
        .await;
    assert_eq!(worker.command().await, Cmd::SetConfig(bootstrap.clone()));
    worker.finish().await;

    let mut api = ApiClient::connect(first.endpoint.clone()).await.unwrap();
    api.set_worker_name(api_request(SetWorkerNameRequest {
        worker_id: WORKER_ID.into(),
        name: name.clone(),
    }))
    .await
    .unwrap();
    api.update_worker_config(api_request(UpdateWorkerConfigRequest {
        worker_id: WORKER_ID.into(),
        config: Some(desired.clone()),
    }))
    .await
    .unwrap();
    let saved = api
        .get_worker(api_request(GetWorkerRequest {
            worker_id: WORKER_ID.into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(!saved.online);
    assert_eq!(saved.name, name);
    assert_eq!(saved.config.as_ref(), Some(&desired));
    drop(api);
    drop(first);

    let second = Runtime::at(database.path()).await;
    let mut worker = second.open_session().await;
    worker.report_settings(Some("Local name"), bootstrap).await;
    assert_eq!(worker.command().await, Cmd::SetConfig(desired));
    assert_eq!(worker.command().await, Cmd::SetName(SetName { name }));
    worker.finish().await;
}

#[derive(Debug, Default, PartialEq, Eq)]
struct StoredResult {
    server: Option<(i32, i32, i32, i64)>,
    snapshots: Vec<(i32, i32)>,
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
async fn runtime_result_persists_before_ack() {
    let runtime = Runtime::start().await;
    let mut worker = runtime.session(None).await;
    let result_id = "runtime-commit-before-ack";

    runtime
        .while_writes_blocked(async {
            worker.result(result_id).await;
            runtime.wait_for_write().await;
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
async fn runtime_blank_result_ids_are_dropped_without_closing_session() {
    let runtime = Runtime::start().await;
    let mut worker = runtime.session(None).await;
    let mut events = runtime.state.events.subscribe();
    let blank_id = " \t\u{2003}";
    let valid_id = "ed1e944c-0acb-433a-a466-3c2843cb519e";

    worker.result("").await;
    worker.result(blank_id).await;
    worker.result(valid_id).await;
    worker.ack(valid_id).await;
    worker.finish().await;

    let server_id = runtime.stored_result(valid_id).await.assert_committed();
    assert!(!runtime.stored_result("").await.claimed);
    assert!(!runtime.stored_result(blank_id).await.claimed);
    assert_eq!(events.try_recv().unwrap().server_id, server_id);
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
}

#[tokio::test]
async fn runtime_lost_ack_replays_once() {
    let runtime = Runtime::start().await;
    let worker = runtime.session(None).await;
    let mut events = runtime.state.events.subscribe();
    let result_id = "0c3fd891-cbb2-4819-8022-e8cf78d16b57";

    runtime
        .while_writes_blocked(async {
            worker.result(result_id).await;
            runtime.wait_for_write().await;
            drop(worker);
        })
        .await;

    let event = bounded("the committed result event", events.recv())
        .await
        .unwrap();
    let original = runtime.stored_result(result_id).await;
    assert_eq!(event.server_id, original.assert_committed());
    assert_eq!(event.kind, ServerEventKind::Catalog);

    let mut replacement = runtime.session(None).await;
    replacement.result(result_id).await;
    replacement.ack(result_id).await;
    assert_eq!(runtime.stored_result(result_id).await, original);
    replacement.finish().await;
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
}

#[tokio::test]
async fn runtime_failed_write_rolls_back_claim() {
    let runtime = Runtime::start().await;
    let worker = runtime.session(None).await;
    let mut events = runtime.state.events.subscribe();
    let result_id = "runtime-rollback";
    runtime
        .execute_ddl(
            "CREATE TRIGGER runtime_reject_snapshot BEFORE INSERT ON player_count_snapshots
            BEGIN SELECT RAISE(ABORT, 'fixture snapshot rejected'); END",
        )
        .await;

    runtime
        .while_writes_blocked(async {
            worker.result(result_id).await;
            runtime.wait_for_write().await;
        })
        .await;
    worker.finish().await;
    runtime
        .execute_ddl("DROP TRIGGER runtime_reject_snapshot")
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
    assert_eq!(events.try_recv().unwrap().server_id, id);
    replacement.finish().await;
}

#[tokio::test]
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
async fn runtime_unpinned_reconnect_uses_reported_settings() {
    let runtime = Runtime::start().await;
    let registry = &runtime.state.registry;
    for (name, interval) in [
        (Some("First reported name"), 600),
        (Some("New reported name"), 604),
        (None, 606),
    ] {
        let config = WorkerConfig {
            update_interval_secs: interval,
            ..Default::default()
        };
        let mut worker = runtime.open_session().await;
        worker.report_settings(name, config.clone()).await;
        assert_eq!(worker.command().await, Cmd::SetConfig(config.clone()));
        let info = registry.get(WORKER_ID).await.unwrap();
        assert_eq!(info.name.as_deref(), name);
        assert_eq!(info.config, Some(config));
        worker.finish().await;
    }
}

async fn assert_name_replay(pinned_name: Option<&str>) {
    let database = TestDatabase::create();
    let runtime = Runtime::at(database.path()).await;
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
    drop(runtime);

    let runtime = Runtime::at(database.path()).await;
    let registry = &runtime.state.registry;
    let mut replacement = runtime.open_session().await;
    let config = WorkerConfig {
        update_interval_secs: 604,
        ..Default::default()
    };
    replacement
        .report_settings(Some("New local name"), config.clone())
        .await;
    assert_eq!(replacement.command().await, Cmd::SetConfig(config));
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

#[tokio::test]
async fn runtime_reconnect_replays_the_concurrent_retune_after_commit() {
    let runtime = Runtime::start().await;
    let registry = &runtime.state.registry;
    let mut previous = runtime.session(None).await;
    let original = WorkerConfig {
        update_interval_secs: 603,
        ..Default::default()
    };
    registry
        .set_config(WORKER_ID, original.clone())
        .await
        .unwrap();
    assert_eq!(previous.command().await, Cmd::SetConfig(original.clone()));

    let next = WorkerConfig {
        update_interval_secs: 604,
        ..Default::default()
    };
    let (tx, mut rx) = mpsc::channel(2);
    let mut retune = pin!(registry.set_config(WORKER_ID, next.clone()));
    let mut reconnect = pin!(registry.register(worker_registration(Some(original.clone()), 0), tx));
    runtime
        .while_writes_blocked(async {
            assert!(poll!(&mut retune).is_pending());
            runtime.wait_for_write().await;
            assert!(poll!(&mut reconnect).is_pending());
            assert_eq!(
                registry.get(WORKER_ID).await.unwrap().config,
                Some(original)
            );
            assert!(matches!(
                rx.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
        })
        .await;
    let (retuned, registered) = bounded("the ordered edits", async {
        tokio::join!(retune, reconnect)
    })
    .await;
    retuned.unwrap();
    registered.unwrap();
    assert_eq!(previous.command().await, Cmd::SetConfig(next.clone()));
    assert_eq!(
        rx.try_recv().unwrap().unwrap().cmd,
        Some(Cmd::SetConfig(next.clone()))
    );
    assert_eq!(registry.get(WORKER_ID).await.unwrap().config, Some(next));
    previous.finish().await;
}

#[tokio::test]
async fn runtime_cancelled_retune_finishes_commit_and_publication() {
    let database = TestDatabase::create();
    let runtime = Runtime::at(database.path()).await;
    let registry = &runtime.state.registry;
    let mut worker = runtime.session(None).await;
    let bootstrap = WorkerConfig {
        update_interval_secs: 604,
        ..Default::default()
    };
    let next = WorkerConfig::default();
    runtime
        .while_writes_blocked(async {
            worker.report_settings(None, bootstrap.clone()).await;
            assert_eq!(worker.command().await, Cmd::SetConfig(bootstrap.clone()));
            let mut retune = Box::pin(registry.set_config(WORKER_ID, next.clone()));
            assert!(poll!(&mut retune).is_pending());
            runtime.wait_for_write().await;
            assert_eq!(
                registry.get(WORKER_ID).await.unwrap().config,
                Some(bootstrap.clone())
            );
            drop(retune);
        })
        .await;

    assert_eq!(worker.command().await, Cmd::SetConfig(next.clone()));
    assert_eq!(
        registry.get(WORKER_ID).await.unwrap().config,
        Some(next.clone())
    );
    worker.finish().await;
    drop(runtime);

    let replacement = Runtime::at(database.path()).await;
    let mut worker = replacement.open_session().await;
    worker.report_settings(Some("Local name"), bootstrap).await;
    assert_eq!(worker.command().await, Cmd::SetConfig(next));
    assert_eq!(
        replacement
            .state
            .registry
            .get(WORKER_ID)
            .await
            .unwrap()
            .name
            .as_deref(),
        Some("Local name")
    );
    worker.finish().await;
}

#[tokio::test]
async fn runtime_live_edits_follow_backpressured_replay_on_the_new_session() {
    let runtime = Runtime::start().await;
    let registry = &runtime.state.registry;
    runtime.session(None).await.finish().await;
    let name = Some("Offline name".into());
    registry.set_name(WORKER_ID, name.clone()).await.unwrap();
    let original = WorkerConfig {
        update_interval_secs: 603,
        ..Default::default()
    };
    registry
        .set_config(WORKER_ID, original.clone())
        .await
        .unwrap();

    let (tx, mut rx) = mpsc::channel(2);
    let queued = ServerCommand {
        cmd: Some(Cmd::Control(1)),
    };
    tx.try_send(Ok(queued.clone())).unwrap();
    let mut reconnect = pin!(registry.register(worker_registration(None, 0), tx));
    assert!(poll!(&mut reconnect).is_pending());
    let mut rename = pin!(registry.set_name(WORKER_ID, None));
    assert!(poll!(&mut rename).is_pending());
    let next = WorkerConfig::default();
    let mut retune = pin!(registry.set_config(WORKER_ID, next.clone()));
    assert!(poll!(&mut retune).is_pending());

    let drain = async {
        assert_eq!(rx.recv().await.unwrap().unwrap(), queued);
        for expected in [
            Cmd::SetConfig(original),
            Cmd::SetName(SetName { name }),
            Cmd::SetName(SetName { name: None }),
            Cmd::SetConfig(next),
        ] {
            assert_eq!(rx.recv().await.unwrap().unwrap().cmd, Some(expected));
        }
    };
    let (registered, renamed, retuned, ()) = bounded("replay and live commands", async {
        tokio::join!(reconnect, rename, retune, drain)
    })
    .await;
    registered.unwrap();
    renamed.unwrap();
    retuned.unwrap();

    drop(rx);
    let desired = WorkerConfig {
        update_interval_secs: 605,
        ..Default::default()
    };
    registry
        .set_config(WORKER_ID, desired.clone())
        .await
        .unwrap();

    let (tx, mut rx) = mpsc::channel(2);
    registry
        .register(worker_registration(None, 0), tx)
        .await
        .unwrap();
    assert_eq!(
        rx.try_recv().unwrap().unwrap().cmd,
        Some(Cmd::SetConfig(desired))
    );
    assert_eq!(
        rx.try_recv().unwrap().unwrap().cmd,
        Some(Cmd::SetName(SetName { name: None }))
    );
}

#[tokio::test]
async fn runtime_failed_storage_does_not_publish_edits_or_replay_bootstrap() {
    let runtime = Runtime::start().await;
    let registry = &runtime.state.registry;
    let mut worker = runtime.session(Some("Local name")).await;
    let desired = WorkerConfig {
        update_interval_secs: 604,
        ..Default::default()
    };
    registry
        .set_config(WORKER_ID, desired.clone())
        .await
        .unwrap();
    assert_eq!(worker.command().await, Cmd::SetConfig(desired.clone()));

    runtime
        .execute_ddl("ALTER TABLE worker_desired_settings RENAME TO inaccessible_settings")
        .await;
    let failed = registry
        .set_config(WORKER_ID, WorkerConfig::default())
        .await
        .unwrap_err();
    assert_eq!(failed.code(), Code::Internal);
    let failed = registry.set_name(WORKER_ID, None).await.unwrap_err();
    assert_eq!(failed.code(), Code::Internal);
    let state = registry.get(WORKER_ID).await.unwrap();
    assert_eq!(state.config, Some(desired.clone()));
    assert_eq!(state.name.as_deref(), Some("Local name"));

    let mut unavailable = runtime.open_session().await;
    unavailable
        .report_settings(None, WorkerConfig::default())
        .await;
    let register_error = bounded("the registration failure", unavailable.incoming.message())
        .await
        .unwrap_err();
    assert_eq!(register_error.code(), Code::Internal);
    drop(unavailable);

    runtime
        .execute_ddl("ALTER TABLE inaccessible_settings RENAME TO worker_desired_settings")
        .await;
    worker.finish().await;
    let mut replacement = runtime.open_session().await;
    replacement
        .report_settings(Some("Recovered local name"), WorkerConfig::default())
        .await;
    assert_eq!(replacement.command().await, Cmd::SetConfig(desired));
    assert_eq!(
        registry.get(WORKER_ID).await.unwrap().name.as_deref(),
        Some("Recovered local name")
    );
    replacement.finish().await;
}

async fn advanced_target(runtime: &Runtime, ip: &str, port: i32) -> i32 {
    let report = ServerReport {
        ip: ip.into(),
        port,
        description_json: "{}".into(),
        protocol: 767,
        version_name: "Synthetic status version".into(),
        loader_evidence: Some(proto::worker::LoaderEvidence::Advertised as i32),
        player_names: vec!["MineSearchKnown".into()],
        ..Default::default()
    };
    crate::persistence::persist_discovered(
        &runtime.state.db,
        report,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .unwrap()
    .unwrap()
}

fn advanced_request(server_id: i32, worker_id: &str) -> Request<AdvancedPingRequest> {
    api_request(AdvancedPingRequest {
        server_id,
        worker_id: worker_id.into(),
    })
}

fn permissions_request(
    server_id: i32,
    worker_id: &str,
    address_revision: i64,
    names: &[&str],
) -> Request<RefreshProbePermissionsRequest> {
    api_request(RefreshProbePermissionsRequest {
        server_id,
        worker_id: worker_id.into(),
        address_revision,
        names: names.iter().map(|name| (*name).into()).collect(),
    })
}

impl Session {
    async fn register_advanced(&mut self, worker_id: &str) {
        self.register_probe_worker(worker_id, false).await;
    }

    async fn register_probe_worker(&mut self, worker_id: &str, supports_permission_refresh: bool) {
        self.send(Kind::Register(Register {
            worker_id: worker_id.into(),
            advanced_probe_version: ADVANCED_PROBE_VERSION,
            supports_permission_refresh,
            ..Default::default()
        }))
        .await;
        assert!(matches!(self.command().await, Cmd::SetConfig(_)));
    }

    async fn reply_to_probe(&mut self, result: advanced_probe_result::Result) -> AdvancedProbeTask {
        let task = self.advanced_task().await;
        self.advanced_reply(task.request_id.clone(), result).await;
        task
    }

    async fn advanced_task(&mut self) -> AdvancedProbeTask {
        let Cmd::AdvancedProbe(task) = self.command().await else {
            panic!("expected Advanced probe command");
        };
        task
    }

    async fn permissions_task(&mut self) -> RefreshProbePermissionsTask {
        let Cmd::RefreshProbePermissions(task) = self.command().await else {
            panic!("expected permission refresh command");
        };
        task
    }

    async fn reply_to_permissions(
        &mut self,
        known_profile: Option<AdvancedProbeAttempt>,
        fresh_profile: Option<AdvancedProbeAttempt>,
    ) -> RefreshProbePermissionsTask {
        let task = self.permissions_task().await;
        self.advanced_reply(
            task.target.as_ref().unwrap().request_id.clone(),
            permissions_result(known_profile, fresh_profile),
        )
        .await;
        task
    }

    async fn advanced_reply(&self, request_id: String, result: advanced_probe_result::Result) {
        self.send(Kind::AdvancedResult(AdvancedProbeResult {
            request_id,
            result: Some(result),
        }))
        .await;
    }
}

fn permissions_result(
    known_profile: Option<AdvancedProbeAttempt>,
    fresh_profile: Option<AdvancedProbeAttempt>,
) -> advanced_probe_result::Result {
    advanced_probe_result::Result::Permissions(ProbePermissionsCompleted {
        attempts: [known_profile, fresh_profile]
            .into_iter()
            .flatten()
            .collect(),
    })
}

fn probe(
    known: AdvancedProbeAttempt,
    fresh: AdvancedProbeAttempt,
) -> advanced_probe_result::Result {
    advanced_probe_result::Result::Completed(AdvancedProbeCompleted {
        protocol: Some(765),
        version_name: Some("Synthetic Advanced version".into()),
        attempts: vec![known, fresh],
    })
}

fn attempt(outcome: AdvancedProbeOutcome, permission_level: Option<u32>) -> AdvancedProbeAttempt {
    AdvancedProbeAttempt {
        outcome: outcome as i32,
        permission_level,
    }
}

fn completed_probe() -> advanced_probe_result::Result {
    probe(
        attempt(AdvancedProbeOutcome::EnteredPlay, Some(0)),
        attempt(AdvancedProbeOutcome::Refused, None),
    )
}

#[tokio::test]
async fn advanced_ping_dispatches_to_the_selected_worker_and_refreshes_ordinary_server_data() {
    let runtime = Runtime::start().await;
    let mut api = ApiClient::connect(runtime.endpoint.clone()).await.unwrap();
    let id = advanced_target(&runtime, "127.0.0.1", 25565).await;
    let multicast_id = advanced_target(&runtime, "224.0.0.1", 25565).await;
    let worker_client = WorkerControlClient::connect(runtime.endpoint.clone())
        .await
        .unwrap();
    assert_eq!(
        worker_client
            .clone()
            .session(tokio_stream::empty::<WorkerMessage>())
            .await
            .unwrap_err()
            .code(),
        Code::Unauthenticated,
    );
    assert_eq!(
        api.ping_server_advanced(AdvancedPingRequest::default())
            .await
            .unwrap_err()
            .code(),
        Code::Unauthenticated,
    );
    for (target, worker, code) in [
        (id, "", Code::InvalidArgument),
        (id, WORKER_ID, Code::NotFound),
        (i32::MAX, WORKER_ID, Code::NotFound),
        (0, WORKER_ID, Code::InvalidArgument),
    ] {
        assert_eq!(
            api.ping_server_advanced(advanced_request(target, worker))
                .await
                .unwrap_err()
                .code(),
            code
        );
    }

    let mut legacy = runtime.open_session().await;
    legacy
        .send(Kind::Register(worker_registration(None, 2)))
        .await;
    assert!(matches!(legacy.command().await, Cmd::SetConfig(_)));
    assert_eq!(
        api.ping_server_advanced(advanced_request(id, WORKER_ID))
            .await
            .unwrap_err()
            .code(),
        Code::FailedPrecondition,
    );
    for with_connection in [true, false] {
        api.ping_server(api_request(PingServerRequest {
            server_id: id,
            worker_id: WORKER_ID.into(),
            with_connection,
        }))
        .await
        .unwrap();
        let Cmd::Ping(task) = legacy.command().await else {
            panic!("expected normal ping")
        };
        assert_eq!(
            (task.ip.as_str(), task.port, task.with_connection),
            ("127.0.0.1", 25565, with_connection)
        );
    }

    let capable_id = "synthetic-capable-worker";
    let mut worker = runtime.open_session().await;
    worker.register_advanced(capable_id).await;
    let info = api
        .get_worker(api_request(GetWorkerRequest {
            worker_id: capable_id.into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(info.supports_advanced_checks);
    assert_eq!(
        api.ping_server_advanced(advanced_request(multicast_id, capable_id))
            .await
            .unwrap_err()
            .code(),
        Code::FailedPrecondition,
    );

    let mut stream = api
        .stream_server_info(api_request(ServerInfoRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    let initial = bounded("initial details", stream.message())
        .await
        .unwrap()
        .unwrap();
    let catalog = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(catalog.players.len(), 1);
    let player_id = catalog.players[0].id;
    api.update_player(api_request(UpdatePlayerRequest {
        id: player_id,
        status: PlayerStatus::Admin as i32,
    }))
    .await
    .unwrap();

    let (run, task) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, capable_id)),
        worker.reply_to_probe(completed_probe()),
    );
    run.unwrap();
    assert_eq!((task.ip.as_str(), task.port), ("127.0.0.1", 25565));
    assert_eq!(task.profiles.len(), SYNTHETIC_PROFILES.len());
    for (profile, expected) in task.profiles.iter().zip(SYNTHETIC_PROFILES) {
        assert_eq!(profile.nick, expected.name);
        assert_eq!(profile.uuid.as_slice(), expected.uuid.as_bytes());
    }
    let mut refresh = bounded("advanced details refresh", stream.message())
        .await
        .unwrap()
        .unwrap();
    assert!(refresh.advanced_ping_update);
    refresh.advanced_ping_update = false;
    assert_eq!(refresh, initial);
    assert_eq!(
        initial.loader_evidence,
        Some(proto::worker::LoaderEvidence::Advertised as i32)
    );
    assert!(!initial.requires_mods);

    let summary = api
        .get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        (
            summary.known_players,
            summary.admin_players,
            summary.samples
        ),
        (1, 1, 1)
    );
    let evidence = summary.advanced_ping.unwrap();
    assert_eq!(evidence.vanilla_entry(), AdvancedLoginOutcome::EnteredPlay);
    assert_eq!(
        evidence.whitelist_evidence(),
        AdvancedWhitelistEvidence::KnownEnteredFreshRefused
    );
    let roster = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(roster.players.len(), 1);
    assert_eq!(roster.players[0].id, player_id);
    assert_eq!(roster.players[0].status(), PlayerStatus::Admin);
    assert_eq!(roster.probe_profiles.len(), 1);
    assert_eq!(roster.players[0].name, roster.probe_profiles[0].name);
    assert_eq!(roster.players[0].permission_level, Some(0));
    assert_eq!(roster.probe_profiles[0].permission_level, Some(0));

    for (result, code) in [
        (
            advanced_probe_result::Result::Failure(AdvancedProbeFailure::TargetRejected as i32),
            Code::FailedPrecondition,
        ),
        (
            probe(
                attempt(AdvancedProbeOutcome::EnteredPlay, Some(5)),
                attempt(AdvancedProbeOutcome::Refused, None),
            ),
            Code::DataLoss,
        ),
    ] {
        let (run, _) = tokio::join!(
            api.ping_server_advanced(advanced_request(id, capable_id)),
            worker.reply_to_probe(result),
        );
        assert_eq!(run.unwrap_err().code(), code);
    }

    let refused = probe(
        attempt(AdvancedProbeOutcome::Refused, None),
        attempt(AdvancedProbeOutcome::Unavailable, None),
    );
    let (run, _) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, capable_id)),
        worker.reply_to_probe(refused),
    );
    run.unwrap();
    let after_retry = api
        .get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(after_retry.advanced_ping.as_ref(), Some(&evidence));

    let fresh_entered = probe(
        attempt(AdvancedProbeOutcome::EnteredPlay, None),
        attempt(AdvancedProbeOutcome::EnteredPlay, None),
    );
    let (run, _) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, capable_id)),
        worker.reply_to_probe(fresh_entered),
    );
    run.unwrap();
    let roster = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    let profiles: Vec<_> = roster
        .probe_profiles
        .iter()
        .map(|p| (p.name.as_str(), p.permission_level))
        .collect();
    assert_eq!(
        profiles,
        [("MineSearchFresh", None), ("MineSearchKnown", Some(0))]
    );
    let search = api
        .search_players(api_request(PlayerSearchRequest {
            name_contains: Some("MineSearch".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(search.players.len(), 2);
    assert!(search.players.iter().all(|p| p.name == "MineSearchKnown"));
    let stats = api
        .get_stats(api_request(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        (
            stats.total_servers,
            stats.total_players,
            stats.admin_players
        ),
        (2, 2, 1)
    );

    let mut conn = runtime.state.db.conn().await.unwrap();
    use crate::schema::server_probe_checks;
    assert_eq!(
        server_probe_checks::table
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        3
    );
    let info = api
        .get_server_info(api_request(ServerInfoRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(info, initial);
}

#[tokio::test]
async fn advanced_ping_ignores_stale_sessions_address_changes_and_deletions() {
    let runtime = Runtime::start().await;
    let mut api = ApiClient::connect(runtime.endpoint.clone()).await.unwrap();
    let mut editor = api.clone();
    let id = advanced_target(&runtime, "192.0.1.2", 25565).await;
    let mut old = runtime.open_session().await;
    old.register_advanced(WORKER_ID).await;
    let mut worker = runtime.open_session().await;
    let (run, stale_task) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, WORKER_ID)),
        async {
            let task = old.advanced_task().await;
            worker.register_advanced(WORKER_ID).await;
            old.advanced_reply(task.request_id.clone(), completed_probe())
                .await;
            task
        }
    );
    assert_eq!(run.unwrap_err().code(), Code::Unavailable);

    let (run, ()) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, WORKER_ID)),
        async {
            let task = worker.advanced_task().await;
            worker
                .advanced_reply(stale_task.request_id, completed_probe())
                .await;
            old.advanced_reply(task.request_id.clone(), completed_probe())
                .await;
            for port in [25568, 25565] {
                editor
                    .overwrite_server(api_request(OverwriteServerRequest {
                        server_id: id,
                        port: Some(port),
                        ..Default::default()
                    }))
                    .await
                    .unwrap();
            }
            worker
                .advanced_reply(task.request_id, completed_probe())
                .await;
        }
    );
    assert_eq!(run.unwrap_err().code(), Code::Aborted);
    let summary = api
        .get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert!(summary.advanced_ping.is_none());

    let (run, ()) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, WORKER_ID)),
        async {
            let task = worker.advanced_task().await;
            editor
                .delete_server(api_request(ServerDeleteRequest { id }))
                .await
                .unwrap();
            let replacement = advanced_target(&runtime, "192.0.1.2", 25565).await;
            assert_ne!(replacement, id);
            worker
                .advanced_reply(task.request_id, completed_probe())
                .await;
        }
    );
    assert_eq!(run.unwrap_err().code(), Code::Aborted);
    let mut conn = runtime.state.db.conn().await.unwrap();
    use crate::schema::{server_probe_checks, server_probe_profiles};
    assert_eq!(
        server_probe_checks::table
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        server_probe_profiles::table
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );

    let replacement = advanced_target(&runtime, "192.0.1.2", 25566).await;
    worker.finish().await;
    assert_eq!(
        api.ping_server_advanced(advanced_request(replacement, WORKER_ID))
            .await
            .unwrap_err()
            .code(),
        Code::Unavailable
    );
}

#[tokio::test]
async fn advanced_pings_on_separate_workers_can_overlap_without_late_results_superseding_newer_evidence()
 {
    let runtime = Runtime::start().await;
    let mut first_api = ApiClient::connect(runtime.endpoint.clone()).await.unwrap();
    let mut second_api = first_api.clone();
    let id = advanced_target(&runtime, "192.0.1.2", 25565).await;
    let mut first_worker = runtime.open_session().await;
    first_worker.register_advanced(WORKER_ID).await;
    let second_worker_id = "parallel-worker";
    let mut second_worker = runtime.open_session().await;
    second_worker.register_advanced(second_worker_id).await;
    let first_run = first_api.ping_server_advanced(advanced_request(id, WORKER_ID));
    let second_run = async {
        let first = first_worker.advanced_task().await;
        assert_eq!(
            second_api
                .ping_server_advanced(advanced_request(id, WORKER_ID))
                .await
                .unwrap_err()
                .code(),
            Code::ResourceExhausted,
        );
        let newer = probe(
            attempt(AdvancedProbeOutcome::EnteredPlay, Some(4)),
            attempt(AdvancedProbeOutcome::EnteredPlay, None),
        );
        let (run, second) = tokio::join!(
            second_api.ping_server_advanced(advanced_request(id, second_worker_id)),
            second_worker.reply_to_probe(newer),
        );
        run.unwrap();
        assert_ne!(first.request_id, second.request_id);
        first_worker
            .advanced_reply(first.request_id, completed_probe())
            .await;
    };
    let (run, ()) = tokio::join!(first_run, second_run);
    run.unwrap();
    let roster = first_api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    let known = roster
        .probe_profiles
        .iter()
        .find(|p| p.name == "MineSearchKnown")
        .unwrap();
    assert_eq!(known.permission_level, Some(4));
    let summary = first_api
        .get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        summary.advanced_ping.unwrap().whitelist_evidence(),
        AdvancedWhitelistEvidence::FreshProfileEntered
    );
}

#[tokio::test]
async fn permission_refresh_selects_allowed_roster_players_and_preserves_advanced_evidence() {
    let runtime = Runtime::start().await;
    let mut api = ApiClient::connect(runtime.endpoint.clone()).await.unwrap();
    let id = advanced_target(&runtime, "192.168.1.2", 25565).await;
    let reserved_id = advanced_target(&runtime, "192.0.2.2", 25565).await;
    let mut legacy = runtime.open_session().await;
    legacy.register_advanced("legacy").await;
    let mut worker = runtime.open_session().await;
    worker.register_probe_worker(WORKER_ID, true).await;
    for (worker_id, supports_permissions) in [("legacy", false), (WORKER_ID, true)] {
        let info = api
            .get_worker(api_request(GetWorkerRequest {
                worker_id: worker_id.into(),
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(info.supports_advanced_checks);
        assert_eq!(info.supports_permission_refresh, supports_permissions);
    }
    let legacy_request = permissions_request(id, "legacy", 0, &["MineSearchKnown"]);
    assert_eq!(
        api.refresh_probe_permissions(legacy_request)
            .await
            .unwrap_err()
            .code(),
        Code::FailedPrecondition
    );
    assert!(
        timeout(Duration::from_millis(50), legacy.incoming.message())
            .await
            .is_err()
    );

    let prior = probe(
        attempt(AdvancedProbeOutcome::EnteredPlay, Some(4)),
        attempt(AdvancedProbeOutcome::Refused, None),
    );
    let (run, _) = tokio::join!(
        api.ping_server_advanced(advanced_request(id, "legacy")),
        legacy.reply_to_probe(prior),
    );
    run.unwrap();
    let mut summary = api
        .get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    let before = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(before.players[0].name, "MineSearchKnown");
    assert_eq!(before.players[0].status(), PlayerStatus::None);
    let mut events = runtime.state.events.subscribe();
    let mut stream = api
        .stream_server_info(api_request(ServerInfoRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    let initial = bounded("initial details", stream.message())
        .await
        .unwrap()
        .unwrap();

    let miss = ["Alex", "minesearchknown", "MineSearchFresh "];
    for (server_id, names) in [
        (id, miss.as_slice()),
        (reserved_id, &["Alex"][..]),
        (id, &["MineSearchFresh"][..]),
    ] {
        let result = api
            .refresh_probe_permissions(permissions_request(server_id, WORKER_ID, 0, names))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            (result.attempted_profiles, result.observed_profiles),
            (0, 0)
        );
    }
    assert!(
        timeout(Duration::from_millis(50), worker.incoming.message())
            .await
            .is_err()
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(
        api.list_players(api_request(PlayerListRequest { server_id: id }))
            .await
            .unwrap()
            .into_inner(),
        before
    );

    let selected = ["MineSearchKnown"];
    let zero = attempt(AdvancedProbeOutcome::EnteredPlay, Some(0));
    let (run, task) = tokio::join!(
        api.refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &selected)),
        worker.reply_to_permissions(Some(zero), None),
    );
    let result = run.unwrap().into_inner();
    let target = task.target.unwrap();
    assert_eq!(target.profiles, [SYNTHETIC_PROFILES[0].to_wire()]);
    assert_eq!((target.ip.as_str(), target.port), ("192.168.1.2", 25565));
    assert_eq!(
        (result.attempted_profiles, result.observed_profiles),
        (1, 1)
    );
    assert_eq!(
        events.try_recv().unwrap().kind,
        ServerEventKind::ProbePermissions
    );
    let mut update = bounded("permission details refresh", stream.message())
        .await
        .unwrap()
        .unwrap();
    assert!(update.probe_permissions_update);
    update.probe_permissions_update = false;
    assert_eq!(update, initial);

    let with_zero = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(with_zero.players[0].id, before.players[0].id);
    assert_eq!(with_zero.players[0].permission_level, Some(0));
    assert_eq!(with_zero.probe_profiles.len(), 1);
    assert_eq!(with_zero.probe_profiles[0].permission_level, Some(0));
    assert!(with_zero.probe_profiles[0].observed_at > before.probe_profiles[0].observed_at);

    use crate::schema::players;
    let mut conn = runtime.state.db.conn().await.unwrap();
    for name in ["MineSearchFresh", "Alex"] {
        diesel::insert_into(players::table)
            .values((
                players::server_id.eq(id),
                players::name.eq(name),
                players::last_seen_at.eq(0),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    drop(conn);
    summary.known_players += 2;

    let unchanged = api
        .refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &["Alex"]))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        (unchanged.attempted_profiles, unchanged.observed_profiles),
        (0, 0)
    );
    assert!(
        timeout(Duration::from_millis(50), worker.incoming.message())
            .await
            .is_err()
    );

    let both = [
        "MineSearchFresh",
        "Alex",
        "MineSearchKnown",
        "MineSearchFresh",
    ];
    let (run, task) = tokio::join!(
        api.refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &both)),
        worker.reply_to_permissions(
            Some(attempt(AdvancedProbeOutcome::Unavailable, None)),
            Some(attempt(AdvancedProbeOutcome::EnteredPlay, Some(2))),
        ),
    );
    let result = run.unwrap().into_inner();
    assert_eq!(
        task.target.unwrap().profiles,
        SYNTHETIC_PROFILES.map(SyntheticProfile::to_wire)
    );
    assert_eq!(
        (result.attempted_profiles, result.observed_profiles),
        (2, 1)
    );
    let roster = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(roster.players.len(), 3);
    for (name, level) in [
        ("MineSearchKnown", Some(0)),
        ("MineSearchFresh", Some(2)),
        ("Alex", None),
    ] {
        assert_eq!(
            roster
                .players
                .iter()
                .find(|player| player.name == name)
                .unwrap()
                .permission_level,
            level
        );
    }
    let search = api
        .search_players(api_request(PlayerSearchRequest {
            permission_level: Some(0),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(search.players.len(), 1);
    assert_eq!(
        (
            search.players[0].server_id,
            search.players[0].permission_level
        ),
        (id, Some(0))
    );
    assert_eq!(roster.probe_profiles.len(), 2);
    assert_eq!(roster.probe_profiles[0].permission_level, Some(2));
    assert_eq!(roster.probe_profiles[1], with_zero.probe_profiles[0]);

    let (run, _) = tokio::join!(
        api.refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &both)),
        worker.reply_to_permissions(Some(zero), None),
    );
    assert_eq!(run.unwrap_err().code(), Code::DataLoss);
    assert_eq!(
        api.get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
            .await
            .unwrap()
            .into_inner(),
        summary
    );
    let mut conn = runtime.state.db.conn().await.unwrap();
    assert_eq!(
        crate::schema::server_probe_checks::table
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn permission_refresh_ignores_stale_revisions_and_late_results() {
    let runtime = Runtime::start().await;
    let mut api = ApiClient::connect(runtime.endpoint.clone()).await.unwrap();
    let mut editor = api.clone();
    let id = advanced_target(&runtime, "192.0.1.2", 25565).await;
    let mut first = runtime.open_session().await;
    first.register_probe_worker(WORKER_ID, true).await;
    let mut second = runtime.open_session().await;
    second.register_probe_worker("second", true).await;
    let known = ["MineSearchKnown"];
    let level = |level| Some(attempt(AdvancedProbeOutcome::EnteredPlay, Some(level)));

    let (run, ()) = tokio::join!(
        api.refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &known)),
        async {
            let task = first.permissions_task().await.target.unwrap();
            assert_eq!(
                editor
                    .ping_server_advanced(advanced_request(id, WORKER_ID))
                    .await
                    .unwrap_err()
                    .code(),
                Code::ResourceExhausted
            );
            let (newer, _) = tokio::join!(
                editor.refresh_probe_permissions(permissions_request(id, "second", 0, &known)),
                second.reply_to_permissions(level(4), None),
            );
            newer.unwrap();
            first
                .advanced_reply(task.request_id, permissions_result(level(2), None))
                .await;
        },
    );
    run.unwrap();
    let roster = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(roster.probe_profiles[0].permission_level, Some(4));

    let (run, ()) = tokio::join!(
        api.refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &known)),
        async {
            let task = first.permissions_task().await.target.unwrap();
            for port in [25568, 25565] {
                editor
                    .overwrite_server(api_request(OverwriteServerRequest {
                        server_id: id,
                        port: Some(port),
                        ..Default::default()
                    }))
                    .await
                    .unwrap();
            }
            first
                .advanced_reply(task.request_id, permissions_result(level(0), None))
                .await;
        },
    );
    assert_eq!(run.unwrap_err().code(), Code::Aborted);
    assert_eq!(
        api.refresh_probe_permissions(permissions_request(id, WORKER_ID, 0, &known))
            .await
            .unwrap_err()
            .code(),
        Code::Aborted
    );
    assert!(
        timeout(Duration::from_millis(50), first.incoming.message())
            .await
            .is_err()
    );
    let roster = api
        .list_players(api_request(PlayerListRequest { server_id: id }))
        .await
        .unwrap()
        .into_inner();
    assert!(roster.probe_profiles.is_empty());
    assert!(
        api.get_server_summary(api_request(ServerSummaryRequest { server_id: id }))
            .await
            .unwrap()
            .into_inner()
            .advanced_ping
            .is_none()
    );
}
