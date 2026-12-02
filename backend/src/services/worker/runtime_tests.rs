use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Once},
    time::Duration,
};

use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_query,
    sql_types::{Bool, Text},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use diesel_migrations::MigrationHarness;
use futures::poll;
use proto::api::{
    GetWorkerRequest, SetWorkerNameRequest, UpdateWorkerConfigRequest, api_client::ApiClient,
    api_server::ApiServer,
};
use proto::worker::{
    Ack, Register, ScanResult, ServerCommand, ServerReport, SetName, WorkerConfig, WorkerMessage,
    scan_result, server_command::Cmd, worker_control_client::WorkerControlClient,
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

use super::WorkerService;
use crate::{
    auth,
    database::DatabaseWrapper,
    registry::WorkerRegistry,
    schema::{player_count_snapshots, processed_results, servers},
    services::api::ApiService,
    state::AppState,
    test_database::TestDatabase,
};

const WORKER_ID: &str = "runtime-worker";
const WORKER_TOKEN: &str = "synthetic-runtime-worker-token";
const SERVER_IP: &str = "192.0.2.42";
const PLAYERS_ONLINE: i16 = 73;
const PLAYERS_MAX: i16 = 100;
const SNAPSHOTS: &str = "player_count_snapshots";
const SETTINGS: &str = "worker_desired_settings";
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
        let database = migrated_database();
        let mut runtime = Self::at(database.url()).await;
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

    async fn while_writes_blocked(&self, table: &str, action: impl Future<Output = ()> + Send) {
        let mut conn = self.state.db.conn().await.unwrap();
        bounded(
            "the gated write",
            conn.transaction::<_, diesel::result::Error, _>(async |conn| {
                sql_query(format!("LOCK TABLE {table} IN SHARE MODE"))
                    .execute(conn)
                    .await?;
                action.await;
                Ok(())
            }),
        )
        .await
        .expect("hold test table lock");
    }

    async fn wait_for_write(&self, table: &str) {
        let mut conn = self.state.db.conn().await.unwrap();
        bounded("the writer to reach the database", async {
            loop {
                let waiting = diesel::select(
                    diesel::dsl::sql::<Bool>("EXISTS (SELECT 1 FROM pg_locks WHERE relation = ")
                    .bind::<Text, _>(table)
                    .sql("::regclass
                        AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                        AND mode = 'RowExclusiveLock' AND NOT granted)"),
                )
                .get_result::<bool>(&mut conn)
                .await
                .unwrap();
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

fn migrated_database() -> TestDatabase {
    let database = TestDatabase::create();
    database
        .connect()
        .run_pending_migrations(crate::MIGRATIONS)
        .expect("migrate isolated runtime test database");
    database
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

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
async fn runtime_offline_worker_edits_survive_backend_replacement() {
    let database = migrated_database();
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
    let first = Runtime::at(database.url()).await;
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

    let second = Runtime::at(database.url()).await;
    let mut worker = second.open_session().await;
    worker.report_settings(Some("Local name"), bootstrap).await;
    assert_eq!(worker.command().await, Cmd::SetConfig(desired));
    assert_eq!(worker.command().await, Cmd::SetName(SetName { name }));
    worker.finish().await;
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
        .while_writes_blocked(SNAPSHOTS, async {
            worker.result(result_id).await;
            runtime.wait_for_write(SNAPSHOTS).await;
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
    assert_eq!(events.try_recv(), Ok(server_id));
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn runtime_lost_ack_replays_once() {
    let runtime = Runtime::start().await;
    let worker = runtime.session(None).await;
    let mut events = runtime.state.events.subscribe();
    let result_id = "0c3fd891-cbb2-4819-8022-e8cf78d16b57";

    runtime
        .while_writes_blocked(SNAPSHOTS, async {
            worker.result(result_id).await;
            runtime.wait_for_write(SNAPSHOTS).await;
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
    runtime.execute_ddl(&format!("ALTER TABLE player_count_snapshots ADD CONSTRAINT runtime_reject_count CHECK (players_online <> {PLAYERS_ONLINE})")).await;

    runtime
        .while_writes_blocked(SNAPSHOTS, async {
            worker.result(result_id).await;
            runtime.wait_for_write(SNAPSHOTS).await;
        })
        .await;
    worker.finish().await;
    runtime
        .execute_ddl("ALTER TABLE player_count_snapshots DROP CONSTRAINT runtime_reject_count")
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
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
async fn runtime_offline_rename_reaches_reconnecting_worker() {
    assert_name_replay(Some("Offline rename")).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
async fn runtime_offline_clear_reaches_reconnecting_worker() {
    assert_name_replay(None).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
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
    let database = migrated_database();
    let runtime = Runtime::at(database.url()).await;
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

    let runtime = Runtime::at(database.url()).await;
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
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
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
    let mut reconnect = pin!(registry.register(WORKER_ID.into(), None, original.clone(), tx));
    runtime
        .while_writes_blocked(SETTINGS, async {
            assert!(poll!(&mut retune).is_pending());
            runtime.wait_for_write(SETTINGS).await;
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
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
async fn runtime_cancelled_retune_finishes_commit_and_publication() {
    let database = migrated_database();
    let runtime = Runtime::at(database.url()).await;
    let registry = &runtime.state.registry;
    let mut worker = runtime.session(None).await;
    let bootstrap = WorkerConfig {
        update_interval_secs: 604,
        ..Default::default()
    };
    let next = WorkerConfig::default();
    runtime
        .while_writes_blocked(SETTINGS, async {
            worker.report_settings(None, bootstrap.clone()).await;
            assert_eq!(worker.command().await, Cmd::SetConfig(bootstrap.clone()));
            let mut retune = Box::pin(registry.set_config(WORKER_ID, next.clone()));
            assert!(poll!(&mut retune).is_pending());
            runtime.wait_for_write(SETTINGS).await;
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

    let replacement = Runtime::at(database.url()).await;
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
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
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
    let mut reconnect =
        pin!(registry.register(WORKER_ID.into(), None, WorkerConfig::default(), tx));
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
        .register(WORKER_ID.into(), None, WorkerConfig::default(), tx)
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
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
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
