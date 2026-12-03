use std::sync::Arc;

use diesel::connection::SimpleConnection;
use futures::TryStreamExt;
use proto::{
    api::{
        AdvancedRunRequest, AdvancedServerRequest, AdvancedStandRequest, Empty,
        ExportServersRequest, JoinStatus, OverwriteServerRequest, PlayerListRequest,
        PlayerSearchRequest, PlayerStatus, ServerInfoRequest, ServerListRequest,
        ServerSnapshotsRequest, ServerSummaryRequest, UpdatePlayerRequest,
        api_client::ApiClient,
        api_server::{Api, ApiServer},
    },
    worker::ServerReport,
};
use tokio::{net::TcpListener, sync::oneshot};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Code, Request, transport::Server};

use super::*;
use crate::{
    auth::{Claims, jwt_encode},
    config::AdvancedConfig,
    persistence::{
        count_update_targets, fetch_update_targets_batch, persist_discovered, persist_offline,
        persist_updated,
    },
    registry::WorkerRegistry,
    server_filters::ServerFilters,
    services::api::ApiService,
    state::AdvancedState,
    test_database::TestDatabase,
};

fn setup(allowed_targets: impl IntoIterator<Item = SocketAddrV4>) -> (TestDatabase, ApiService) {
    let database = TestDatabase::create();
    let db = Arc::new(DatabaseWrapper::establish(database.path()));
    let service = ApiService {
        state: Arc::new(AppState {
            registry: Arc::new(WorkerRegistry::new(db.clone())),
            db,
            events: Default::default(),
            advanced: AdvancedState {
                config: AdvancedConfig {
                    allowed_targets: allowed_targets.into_iter().collect(),
                },
                ..Default::default()
            },
        }),
    };
    (database, service)
}

fn signed<T>(body: T) -> Request<T> {
    let now = chrono::Utc::now().timestamp() as usize;
    let token = jwt_encode(&Claims {
        exp: now + 60,
        iat: now,
    })
    .unwrap();
    let mut request = Request::new(body);
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

async fn discover(state: &AppState, addr: SocketAddrV4) -> i32 {
    persist_discovered(
        &state.db,
        ServerReport {
            ip: addr.ip().to_string(),
            port: i32::from(addr.port()),
            version_name: "Synthetic status".into(),
            protocol: 765,
            description_json: "{}".into(),
            ..Default::default()
        },
        &addr.to_string(),
    )
    .await
    .unwrap()
    .unwrap()
}

fn localhost(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
}

fn result(
    known: Outcome,
    known_level: Option<u8>,
    fresh: Outcome,
    fresh_level: Option<u8>,
) -> CheckResult {
    CheckResult {
        version_name: Some("Synthetic checked version".into()),
        protocol: Some(765),
        known: Observation {
            outcome: known,
            permission: known_level,
        },
        fresh: Observation {
            outcome: fresh,
            permission: fresh_level,
        },
    }
}

#[tokio::test]
async fn advanced_rpc_authentication_precedes_validation() {
    let (_database, api) = setup([]);
    let codes = [
        api.list_advanced(Request::new(Empty {}))
            .await
            .unwrap_err()
            .code(),
        api.promote_to_advanced(Request::new(AdvancedServerRequest::default()))
            .await
            .unwrap_err()
            .code(),
        api.remove_from_advanced(Request::new(AdvancedServerRequest::default()))
            .await
            .unwrap_err()
            .code(),
        api.register_advanced_stand(Request::new(AdvancedStandRequest::default()))
            .await
            .unwrap_err()
            .code(),
        api.run_advanced_checks(Request::new(AdvancedRunRequest::default()))
            .await
            .unwrap_err()
            .code(),
        api.list_advanced_players(Request::new(AdvancedServerRequest::default()))
            .await
            .unwrap_err()
            .code(),
        api.set_advanced_player_permission(Request::new(AdvancedPermissionRequest {
            manual_permission_level: Some(99),
            ..Default::default()
        }))
        .await
        .unwrap_err()
        .code(),
    ];
    assert_eq!(codes, [Code::Unauthenticated; 7]);
}

#[tokio::test]
async fn advanced_catalog_enrollment_and_allowlist_are_independent() {
    let configured = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 2), 25565);
    let loopback = localhost(25566);
    let (_database, api) = setup([configured, loopback]);
    let state = &api.state;
    let catalog_only = discover(state, SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 25565)).await;
    let provisioned = discover(state, configured).await;

    assert_eq!(
        api.promote_to_advanced(signed(AdvancedServerRequest {
            server_id: i32::MAX
        }))
        .await
        .unwrap_err()
        .code(),
        Code::NotFound
    );
    let response = api
        .run_advanced_checks(signed(AdvancedRunRequest {
            server_ids: vec![provisioned],
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        response.failures,
        [AdvancedRunFailure {
            server_id: provisioned,
            message: "server is not in the Advanced queue".into(),
        }]
    );
    assert_eq!(
        api.register_advanced_stand(signed(AdvancedStandRequest { port: 25565 }))
            .await
            .unwrap_err()
            .code(),
        Code::FailedPrecondition
    );

    for server_id in [catalog_only, catalog_only, provisioned] {
        api.promote_to_advanced(signed(AdvancedServerRequest { server_id }))
            .await
            .unwrap();
    }
    for _ in 0..2 {
        api.register_advanced_stand(signed(AdvancedStandRequest { port: 25566 }))
            .await
            .unwrap();
    }

    let queue = api
        .list_advanced(signed(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(queue.development_ports, [25566]);
    assert_eq!(
        queue
            .entries
            .iter()
            .map(|e| (e.server_id, e.can_run, e.development_only))
            .collect::<Vec<_>>(),
        [
            (catalog_only, false, false),
            (provisioned, true, false),
            (provisioned + 1, true, true)
        ]
    );
    assert!(queue.entries.iter().all(|e| e.checks.is_empty()));
    assert_eq!(queue.entries[2].ip, "127.0.0.1");

    for ids in [vec![provisioned; MAX_BATCH + 1], vec![]] {
        let error = run_with(state, ids, async |_| {
            panic!("invalid batch started a check")
        })
        .await
        .unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument);
    }
    let mixed = run_with(
        state,
        vec![i32::MAX, provisioned, catalog_only],
        async |addr| {
            assert_eq!(addr, configured);
            result(Outcome::Unavailable, None, Outcome::Unavailable, None)
        },
    )
    .await
    .unwrap();
    assert_eq!(mixed.queue.unwrap().entries[1].checks.len(), 1);
    assert_eq!(
        mixed.failures,
        [
            AdvancedRunFailure {
                server_id: catalog_only,
                message: "server has no configured Advanced endpoint".into(),
            },
            AdvancedRunFailure {
                server_id: i32::MAX,
                message: "server is not in the Advanced queue".into(),
            }
        ]
    );
    for _ in 0..2 {
        api.remove_from_advanced(signed(AdvancedServerRequest {
            server_id: catalog_only,
        }))
        .await
        .unwrap();
    }
    let ordinary = api
        .get_server_info(signed(ServerInfoRequest {
            server_id: catalog_only,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ordinary.ip, "192.0.2.1");
}

#[tokio::test]
async fn advanced_run_rpc_records_unavailable_from_configured_loopback() {
    let listener = TcpListener::bind(localhost(0)).await.unwrap();
    let std::net::SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    let (_database, api) = setup([addr]);
    let server_id = discover(&api.state, addr).await;
    let rpc_listener = TcpListener::bind(localhost(0)).await.unwrap();
    let rpc_addr = rpc_listener.local_addr().unwrap();
    let backend = tokio::spawn(
        Server::builder()
            .add_service(ApiServer::new(api))
            .serve_with_incoming(TcpListenerStream::new(rpc_listener)),
    );
    let mut client = ApiClient::connect(format!("http://{rpc_addr}"))
        .await
        .unwrap();
    client
        .promote_to_advanced(signed(AdvancedServerRequest { server_id }))
        .await
        .unwrap();

    let fixture = tokio::spawn(async move {
        let (connection, peer) = listener.accept().await.unwrap();
        assert!(peer.ip().is_loopback());
        drop(connection);
    });
    let response = client
        .run_advanced_checks(signed(AdvancedRunRequest {
            server_ids: vec![server_id, server_id, i32::MAX],
        }))
        .await
        .unwrap()
        .into_inner();
    fixture.await.unwrap();
    backend.abort();
    assert_eq!(response.failures.len(), 1);
    assert_eq!(response.failures[0].server_id, i32::MAX);
    let queue = response.queue.unwrap();
    let [check] = &queue.entries[0].checks[..] else {
        panic!("expected exactly one check")
    };
    assert_eq!(check.protocol, None);
    assert_eq!(check.known_profile(), Outcome::Unavailable);
    assert_eq!(check.fresh_profile(), Outcome::Unavailable);
    assert_eq!(check.whitelist_evidence(), Whitelist::Unknown);
}

#[tokio::test]
async fn advanced_fixture_records_stay_out_of_ordinary_catalog_views() {
    let [ordinary, fixture] = [25574, 25575].map(localhost);
    let (_database, api) = setup([ordinary, fixture]);
    let state = &api.state;
    let ordinary_id = discover(state, ordinary).await;
    for addr in [ordinary, fixture] {
        api.register_advanced_stand(signed(AdvancedStandRequest {
            port: u32::from(addr.port()),
        }))
        .await
        .unwrap();
    }

    let entries = list(state).await.unwrap().entries;
    let [catalog, stand] = entries.as_slice() else {
        panic!("expected an ordinary entry and a development stand")
    };
    assert_eq!(catalog.server_id, ordinary_id);
    assert!(!catalog.development_only);
    assert!(stand.development_only);
    let fixture_id = stand.server_id;
    let response = run_with(state, vec![fixture_id, ordinary_id], async |_| {
        result(Outcome::EnteredPlay, Some(0), Outcome::EnteredPlay, Some(2))
    })
    .await
    .unwrap();
    assert!(response.failures.is_empty());
    let stand_players = api
        .list_advanced_players(signed(AdvancedServerRequest {
            server_id: fixture_id,
        }))
        .await
        .unwrap()
        .into_inner()
        .players;
    assert_eq!(stand_players.len(), 2);
    let stand_player = stand_players[0].player.as_ref().unwrap();
    api.set_advanced_player_permission(signed(AdvancedPermissionRequest {
        server_id: fixture_id,
        player_id: stand_player.id,
        manual_permission_level: Some(3),
    }))
    .await
    .unwrap();
    api.update_player(signed(UpdatePlayerRequest {
        id: stand_player.id,
        status: PlayerStatus::Admin as i32,
    }))
    .await
    .unwrap();
    let updated = list_players(&state.db, fixture_id).await.unwrap();
    assert_eq!(updated.players[0].manual_permission_level, Some(3));
    assert_eq!(
        updated.players[0].player.as_ref().unwrap().status(),
        PlayerStatus::Admin
    );

    let request = ServerListRequest {
        query: Some("127.0.0.1".into()),
        has_players: Some(false),
        has_none_players: Some(false),
        ..Default::default()
    };
    let listed = api
        .list_servers(signed(request.clone()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        listed
            .servers
            .iter()
            .map(|server| server.id)
            .collect::<Vec<_>>(),
        [ordinary_id]
    );
    for filters in [
        ServerListRequest {
            has_players: Some(true),
            ..Default::default()
        },
        ServerListRequest {
            has_none_players: Some(true),
            ..Default::default()
        },
    ] {
        let listed = api
            .list_servers(signed(filters))
            .await
            .unwrap()
            .into_inner();
        assert!(listed.servers.is_empty());
    }
    let chunks: Vec<_> = api
        .export_servers(signed(ExportServersRequest {
            filters: Some(request),
            max_rows: None,
        }))
        .await
        .unwrap()
        .into_inner()
        .try_collect()
        .await
        .unwrap();
    let csv = chunks
        .into_iter()
        .map(|chunk| chunk.csv)
        .collect::<String>();
    assert_eq!(csv.lines().count(), 2);
    assert!(csv.contains(&format!(",127.0.0.1,{},", ordinary.port())));

    let filters = ServerFilters::default();
    assert_eq!(count_update_targets(&state.db, &filters).await.unwrap(), 1);
    let targets = fetch_update_targets_batch(&state.db, &filters, None, 10)
        .await
        .unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].port, i32::from(ordinary.port()));
    assert_eq!(
        api.get_server_info(signed(ServerInfoRequest {
            server_id: fixture_id
        }))
        .await
        .unwrap_err()
        .code(),
        Code::NotFound
    );
    let summary = api
        .get_server_summary(signed(ServerSummaryRequest {
            server_id: ordinary_id,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(summary.known_players, 0);
    assert_eq!(summary.admin_players, 0);
    for server_id in [ordinary_id, fixture_id] {
        assert!(
            api.list_players(signed(PlayerListRequest { server_id }))
                .await
                .unwrap()
                .into_inner()
                .players
                .is_empty()
        );
    }
    for name in [Some("MineSearch".into()), Some("Mi".into()), None] {
        let search = api
            .search_players(signed(PlayerSearchRequest {
                name_contains: name,
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(search.players.is_empty());
    }
    let stats = api.get_stats(signed(Empty {})).await.unwrap().into_inner();
    assert_eq!(stats.total_servers, 1);
    assert_eq!(stats.total_players, 0);
    assert_eq!(stats.admin_players, 0);
    assert_eq!(stats.version_distribution.len(), 1);
    assert_eq!(stats.version_distribution[0].version, "Synthetic status");

    let mut report = ServerReport {
        ip: fixture.ip().to_string(),
        port: i32::from(fixture.port()),
        description_json: "{}".into(),
        player_names: vec![KNOWN_PROFILE.into()],
        ..Default::default()
    };
    assert_eq!(
        persist_discovered(&state.db, report.clone(), "fixture-discovery")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        persist_updated(&state.db, report.clone(), "fixture-update")
            .await
            .unwrap(),
        None
    );
    let snapshots = api
        .get_server_snapshots(signed(ServerSnapshotsRequest {
            server_id: fixture_id,
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(snapshots.snapshots.is_empty());
    assert_eq!(
        persist_offline(&state.db, &report.ip, None, "ordinary-offline")
            .await
            .unwrap(),
        Some(ordinary_id)
    );

    report.port = i32::from(ordinary.port());
    assert_eq!(
        persist_discovered(&state.db, report, "ordinary-player")
            .await
            .unwrap(),
        Some(ordinary_id)
    );
    let ordinary_players = api
        .list_players(signed(PlayerListRequest {
            server_id: ordinary_id,
        }))
        .await
        .unwrap()
        .into_inner()
        .players;
    assert_eq!(ordinary_players.len(), 1);
    assert_eq!(ordinary_players[0].name, KNOWN_PROFILE);
    let advanced = list_players(&state.db, ordinary_id).await.unwrap();
    let known = advanced
        .players
        .iter()
        .find(|row| row.player.as_ref() == ordinary_players.first())
        .unwrap();
    assert_eq!(known.observed_permission_level, Some(0));
    assert_eq!(
        api.get_stats(signed(Empty {}))
            .await
            .unwrap()
            .into_inner()
            .total_players,
        1
    );
}

#[tokio::test]
async fn advanced_permissions_and_history_stay_independent_of_catalog_updates() {
    let addr = localhost(25567);
    let (_database, api) = setup([addr]);
    let state = &api.state;
    let server_id = discover(state, addr).await;
    let other_server = discover(state, localhost(25568)).await;
    promote(&state.db, server_id).await.unwrap();
    promote(&state.db, other_server).await.unwrap();
    let target = run_targets(state, vec![server_id])
        .await
        .unwrap()
        .0
        .pop()
        .unwrap();

    let first = store_check(
        &state.db,
        &target,
        result(Outcome::EnteredPlay, Some(2), Outcome::Refused, Some(3)),
    );
    first.await.unwrap();
    let entries = list(state).await.unwrap().entries;
    assert_eq!(
        entries[0].checks[0].whitelist_evidence(),
        Whitelist::KnownEnteredFreshRefused
    );
    assert_eq!(entries[0].checks[0].protocol, Some(765));
    assert_eq!(entries[0].version_name, "Synthetic checked version");

    let initial = list_players(&state.db, server_id).await.unwrap().players;
    let [known] = &initial[..] else {
        panic!("expected one observed player")
    };
    let player = known.player.as_ref().unwrap();
    assert_eq!(player.name, KNOWN_PROFILE);
    assert_eq!(known.observed_permission_level, Some(2));
    assert_eq!(known.effective_permission_level, Some(2));

    let mut permission = AdvancedPermissionRequest {
        server_id,
        player_id: player.id,
        manual_permission_level: Some(5),
    };
    assert_eq!(
        api.set_advanced_player_permission(signed(permission))
            .await
            .unwrap_err()
            .code(),
        Code::InvalidArgument
    );
    permission.manual_permission_level = Some(0);
    assert_eq!(
        api.set_advanced_player_permission(signed(AdvancedPermissionRequest {
            server_id: other_server,
            ..permission
        }))
        .await
        .unwrap_err()
        .code(),
        Code::NotFound
    );
    api.set_advanced_player_permission(signed(permission))
        .await
        .unwrap();
    api.update_player(signed(UpdatePlayerRequest {
        id: player.id,
        status: PlayerStatus::Admin as i32,
    }))
    .await
    .unwrap();

    store_check(
        &state.db,
        &target,
        result(Outcome::ProfileOnly, Some(4), Outcome::EnteredPlay, Some(2)),
    )
    .await
    .unwrap();
    let after_play = list(state).await.unwrap().entries;
    assert_eq!(
        after_play[0].checks[0].whitelist_evidence(),
        Whitelist::FreshProfileEntered
    );

    for _ in 0..24 {
        store_check(
            &state.db,
            &target,
            result(Outcome::Unavailable, None, Outcome::Refused, None),
        )
        .await
        .unwrap();
    }

    let latest = list(state).await.unwrap().entries;
    assert_eq!(latest[0].checks.len(), 20);
    assert!(
        latest[0]
            .checks
            .iter()
            .all(|check| check.whitelist_evidence() == Whitelist::Unknown)
    );

    let advanced = api
        .list_advanced_players(signed(AdvancedServerRequest { server_id }))
        .await
        .unwrap()
        .into_inner();
    let known_after = advanced
        .players
        .iter()
        .find(|p| p.player.as_ref().unwrap().name == KNOWN_PROFILE)
        .unwrap();
    assert_eq!(known_after.manual_permission_level, Some(0));
    assert_eq!(known_after.effective_permission_level, Some(0));
    assert_eq!(
        known_after.observed_permission_level,
        known.observed_permission_level
    );
    assert_eq!(known_after.observed_at, known.observed_at);
    assert_eq!(
        known_after.player.as_ref().unwrap().last_seen_at,
        player.last_seen_at
    );
    assert_eq!(
        known_after.player.as_ref().unwrap().status(),
        PlayerStatus::Admin
    );
    let fresh = advanced
        .players
        .iter()
        .find(|p| p.player.as_ref().unwrap().name == FRESH_PROFILE)
        .unwrap();
    assert_eq!(fresh.observed_permission_level, Some(2));
    assert_eq!(fresh.manual_permission_level, None);
    assert_eq!(fresh.effective_permission_level, Some(2));

    let ordinary = api
        .get_server_info(signed(ServerInfoRequest { server_id }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ordinary.join_status(), JoinStatus::Undetermined);
    assert!(!ordinary.requires_mods);
    assert_eq!(ordinary.disconnect_reason_html, None);
    assert_eq!(ordinary.loader_evidence, None);
    assert_eq!(ordinary.version_name, "Synthetic status");

    permission.manual_permission_level = None;
    api.set_advanced_player_permission(signed(permission))
        .await
        .unwrap();
    let cleared = list_players(&state.db, server_id)
        .await
        .unwrap()
        .players
        .into_iter()
        .find(|p| p.player.as_ref().unwrap().id == player.id)
        .unwrap();
    assert_eq!(cleared.manual_permission_level, None);
    assert_eq!(cleared.effective_permission_level, Some(2));
    assert_eq!(cleared.observed_at, known.observed_at);

    remove(&state.db, server_id).await.unwrap();
    assert_eq!(
        list_players(&state.db, server_id).await.unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(
        set_permission(&state.db, permission)
            .await
            .unwrap_err()
            .code(),
        Code::NotFound
    );
    promote(&state.db, server_id).await.unwrap();
    assert!(list(state).await.unwrap().entries[0].checks.is_empty());
    assert_eq!(
        list_players(&state.db, server_id)
            .await
            .unwrap()
            .players
            .len(),
        2
    );
}

#[tokio::test]
async fn advanced_roster_keeps_recent_observations_visible_at_capacity() {
    let addr = localhost(25567);
    let (_database, api) = setup([addr]);
    let db = &api.state.db;
    let server_id = discover(&api.state, addr).await;
    promote(db, server_id).await.unwrap();

    {
        let mut connection = conn(db).await.unwrap();
        store_player_observation(&mut connection, server_id, KNOWN_PROFILE, 0, 1000)
            .await
            .unwrap();
        diesel::sql_query(
            "WITH RECURSIVE names(number) AS (
                SELECT 1 UNION ALL SELECT number + 1 FROM names WHERE number < ?2
             )
             INSERT INTO players (server_id, name, last_seen_at)
             SELECT ?1, 'Player' || number, 2000 FROM names",
        )
        .bind::<Integer, _>(server_id)
        .bind::<BigInt, _>(MAX_SERVER_PLAYERS)
        .execute(&mut connection)
        .await
        .unwrap();
        store_player_observation(&mut connection, server_id, KNOWN_PROFILE, 2, 3000)
            .await
            .unwrap();
    }

    let roster = list_players(db, server_id).await.unwrap().players;
    assert_eq!(roster.len(), MAX_SERVER_PLAYERS as usize);
    let observed = &roster[0];
    let player = observed.player.as_ref().unwrap();
    assert_eq!(player.name, KNOWN_PROFILE);
    assert_eq!(player.last_seen_at, timestamp(1000));
    assert_eq!(observed.observed_at, Some(timestamp(3000)));
    assert_eq!(observed.effective_permission_level, Some(2));
    assert_eq!(roster[1].effective_permission_level, None);
}

#[tokio::test]
async fn advanced_concurrent_runs_and_address_changes_cannot_store_stale_results() {
    let [first, addr, removed, last] = [25569, 25570, 25571, 25572].map(localhost);
    let (_database, api) = setup([first, addr, removed, last]);
    let state = &api.state;
    let first_id = discover(state, first).await;
    let server_id = discover(state, addr).await;
    let removed_id = discover(state, removed).await;
    let last_id = discover(state, last).await;
    let selected = vec![first_id, server_id, removed_id, last_id];
    for id in &selected {
        promote(&state.db, *id).await.unwrap();
    }
    let target = run_targets(state, vec![server_id])
        .await
        .unwrap()
        .0
        .pop()
        .unwrap();
    store_check(
        &state.db,
        &target,
        result(Outcome::EnteredPlay, Some(2), Outcome::ProfileOnly, None),
    )
    .await
    .unwrap();
    let player = list_players(&state.db, server_id).await.unwrap().players[0]
        .player
        .clone()
        .unwrap();
    let permission = AdvancedPermissionRequest {
        server_id,
        player_id: player.id,
        manual_permission_level: Some(4),
    };
    set_permission(&state.db, permission).await.unwrap();

    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let started_tx = tokio::sync::Mutex::new(Some(started_tx));
    let release_rx = tokio::sync::Mutex::new(Some(release_rx));

    let run = run_with(state, selected, async |target| {
        assert_ne!(target, removed);
        if target == addr {
            started_tx.lock().await.take().unwrap().send(()).unwrap();
            release_rx.lock().await.take().unwrap().await.unwrap();
        }
        result(Outcome::EnteredPlay, Some(1), Outcome::Refused, None)
    });
    let edit = async {
        started_rx.await.unwrap();
        let overlapping = run_with(state, vec![server_id], async |_| panic!("parallel probe"))
            .await
            .unwrap_err();
        assert_eq!(overlapping.code(), Code::ResourceExhausted);
        remove(&state.db, removed_id).await.unwrap();
        for port in [25573, i32::from(addr.port())] {
            api.overwrite_server(signed(OverwriteServerRequest {
                server_id,
                port: Some(port),
                ..Default::default()
            }))
            .await
            .unwrap();
        }
        release_tx.send(()).unwrap();
    };
    let (run, ()) = tokio::join!(run, edit);
    let response = run.unwrap();
    assert_eq!(
        response.failures,
        [server_id, removed_id].map(|server_id| AdvancedRunFailure {
            server_id,
            message: "server was removed from Advanced or its address changed".into(),
        })
    );
    let queue = response.queue.unwrap();
    assert_eq!(
        queue
            .entries
            .iter()
            .map(|entry| (entry.server_id, entry.checks.len()))
            .collect::<Vec<_>>(),
        [(first_id, 1), (server_id, 0), (last_id, 1)]
    );
    assert!(queue.entries[1].can_run);
    let after_edit = list_players(&state.db, server_id)
        .await
        .unwrap()
        .players
        .pop()
        .unwrap();
    assert_eq!(after_edit.manual_permission_level, Some(4));
    assert_eq!(after_edit.observed_permission_level, None);
    assert_eq!(after_edit.observed_at, None);

    let stale = run_with(state, vec![server_id], async |_| {
        remove(&state.db, server_id).await.unwrap();
        promote(&state.db, server_id).await.unwrap();
        result(Outcome::EnteredPlay, Some(1), Outcome::Refused, None)
    })
    .await
    .unwrap();
    assert_eq!(stale.failures.len(), 1);
    assert_eq!(stale.failures[0].server_id, server_id);
    assert!(stale.queue.unwrap().entries[1].checks.is_empty());

    let listed = run_with(state, vec![server_id], async |_| {
        result(Outcome::EnteredPlay, Some(1), Outcome::Refused, None)
    })
    .await
    .unwrap();
    assert!(listed.failures.is_empty());
    assert_eq!(listed.queue.unwrap().entries[1].checks.len(), 1);
    api.delete_server(signed(proto::api::ServerDeleteRequest { id: server_id }))
        .await
        .unwrap();
    assert_eq!(
        list(state)
            .await
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.server_id)
            .collect::<Vec<_>>(),
        [first_id, last_id]
    );
}

#[test]
fn advanced_migrations_preserve_existing_statuses_and_search() {
    use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

    const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

    let database = TestDatabase::create();
    let mut conn = database.connect();
    conn.revert_last_migration(MIGRATIONS).unwrap();
    conn.batch_execute(
        "INSERT INTO servers (id, ip, port, version_name, protocol, description, is_online_mode,
                              requires_mods, created_at, updated_at)
         VALUES (1, '127.0.0.1', 25565, 'Synthetic fixture', 765, '{}', FALSE, FALSE, 10, 10);
         INSERT INTO players (id, server_id, name, status, last_seen_at)
         VALUES (1, 1, 'LegacyFixture', 'admin', 10);",
    )
    .unwrap();
    drop(conn);
    DatabaseWrapper::migrate(database.path()).unwrap();

    let mut conn = database.connect();
    let player_metadata: (bool, Option<i32>, Option<i32>, Option<i64>) =
        diesel::RunQueryDsl::first(
            players::table.select((
                players::permission_only,
                players::manual_permission_level,
                players::observed_permission_level,
                players::observed_at,
            )),
            &mut conn,
        )
        .unwrap();
    assert_eq!(player_metadata, (false, None, None, None));
    assert!(
        !diesel::RunQueryDsl::first::<bool>(
            servers::table.select(servers::development_only),
            &mut conn,
        )
        .unwrap()
    );
    conn.batch_execute(
        "INSERT INTO servers (id, ip, port, version_name, protocol, description, is_online_mode,
                              requires_mods, created_at, updated_at, development_only)
         VALUES (2, '127.0.0.1', 25566, 'Development fixture', 765, '{}', FALSE, FALSE, 10, 10, TRUE);
         INSERT INTO players (id, server_id, name, last_seen_at, permission_only)
         VALUES (2, 1, 'PermissionFixture', 10, TRUE), (3, 2, 'StandFixture', 10, TRUE);",
    )
    .unwrap();
    for migration_direction in [true, false] {
        if !migration_direction {
            conn.revert_last_migration(MIGRATIONS).unwrap();
        }
        let count = diesel::RunQueryDsl::get_result::<i64>(
            diesel::select(diesel::dsl::sql::<BigInt>(
                "count(*) FROM players WHERE status = 'admin' AND last_seen_at = 10
                 AND id IN (SELECT rowid FROM player_search WHERE player_search MATCH 'Legacy')",
            )),
            &mut conn,
        )
        .unwrap();
        assert_eq!(count, 1);
    }
    for sql in ["count(*) FROM servers", "count(*) FROM players"] {
        let count = diesel::RunQueryDsl::get_result::<i64>(
            diesel::select(diesel::dsl::sql::<BigInt>(sql)),
            &mut conn,
        )
        .unwrap();
        assert_eq!(count, 1, "{sql}");
    }
}
