use std::sync::Arc;

use diesel::{RunQueryDsl, connection::SimpleConnection, dsl::sql, select, sql_types::Bool};
use futures::StreamExt;
use proto::{
    api::{
        ExportServersRequest, PlayerSearchRequest, ServerListRequest, ServerSnapshotsRequest,
        ServerSort,
    },
    worker::{ServerExtra, ServerReport},
};

use super::{export, players, servers};
use crate::{database::DatabaseWrapper, persistence, test_database::TestDatabase};

fn report(ip: &str, online: i32, ping: Option<i64>) -> ServerReport {
    ServerReport {
        ip: ip.into(),
        port: 25565,
        version_name: "Paper 1.21".into(),
        protocol: 767,
        description_json: r#"{"text":"§chello\u0000 world"}"#.into(),
        players_online: online,
        players_max: 100,
        ping,
        ..Default::default()
    }
}

fn ips(list: &proto::api::ServerListResponse) -> Vec<&str> {
    list.servers.iter().map(|s| s.ip.as_str()).collect()
}

#[tokio::test]
async fn runtime_snapshots_follow_report_write_order() {
    let database = TestDatabase::create();
    let mut blocker = database.connect();
    let db = DatabaseWrapper::establish(database.path());
    let ip = "192.0.2.1";
    let server_id = persistence::persist_discovered(&db, report(ip, 5, None), "initial")
        .await
        .unwrap()
        .unwrap();

    blocker
        .batch_execute(
            "UPDATE player_count_snapshots SET recorded_at = 4102444800000000;
                        BEGIN IMMEDIATE;",
        )
        .unwrap();
    let mut writes = Box::pin(async {
        tokio::join!(
            persistence::persist_updated(&db, report(ip, 17, None), "first"),
            persistence::persist_updated(&db, report(ip, 11, None), "second"),
        )
    });
    assert!(futures::poll!(&mut writes).is_pending());
    assert!(
        !select(sql::<Bool>(
            "EXISTS (SELECT 1 FROM processed_results WHERE result_id IN ('first', 'second'))",
        ))
        .get_result::<bool>(&mut blocker)
        .unwrap()
    );
    blocker.batch_execute("COMMIT").unwrap();
    let (first, second) = writes.await;
    assert_eq!(first.unwrap(), Some(server_id));
    assert_eq!(second.unwrap(), Some(server_id));

    let current = servers::load_info(&db, server_id).await.unwrap();
    let history = servers::snapshots(
        &db,
        ServerSnapshotsRequest {
            server_id,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let counts: Vec<_> = history.snapshots.iter().map(|s| s.players_online).collect();
    assert_eq!(counts[0], current.online);
    assert_eq!(counts[2], 5);
    assert!(matches!(&counts[..2], [17, 11] | [11, 17]));
    let timestamps: Vec<_> = history
        .snapshots
        .iter()
        .map(|s| {
            chrono::DateTime::parse_from_rfc3339(&s.recorded_at)
                .unwrap()
                .timestamp_micros()
        })
        .collect();
    assert_eq!(
        timestamps,
        [4102444800000002, 4102444800000001, 4102444800000000]
    );
}

#[tokio::test]
async fn persistence_and_queries_against_sqlite() {
    let database = TestDatabase::create();
    let db = Arc::new(DatabaseWrapper::establish(database.path()));

    let a = persistence::persist_discovered(&db, report("10.0.0.1", 5, Some(50)), "r1")
        .await
        .unwrap()
        .expect("first write applies");
    assert_eq!(
        persistence::persist_discovered(&db, report("10.0.0.1", 5, Some(50)), "r1")
            .await
            .unwrap(),
        None,
        "replay is skipped"
    );
    let b = persistence::persist_discovered(&db, report("10.0.0.2", 70_000, Some(10)), "r2")
        .await
        .unwrap()
        .unwrap();
    persistence::persist_discovered(&db, report("10.0.0.3", 5, None), "r3")
        .await
        .unwrap();

    let mut hostile = report("10.0.0.4", 1, Some(99));
    hostile.version_name = "bad\0version".into();
    hostile.player_names = vec!["nul\0name".into(), "100%_real".into(), "plain".into()];
    hostile.favicon = Some("https://evil.test/x.png".into());
    hostile.extra = Some(ServerExtra {
        is_online_mode: false,
        disconnect_reason_json: Some(r#""kicked""#.into()),
    });
    let d = persistence::persist_discovered(&db, hostile, "r4")
        .await
        .unwrap()
        .expect("NUL input stored");

    let info = servers::load_info(&db, b).await.unwrap();
    assert_eq!(info.online, i16::MAX as i32, "player count saturates");
    let info = servers::load_info(&db, d).await.unwrap();
    assert_eq!(info.version_name, "badversion");
    assert_eq!(info.favicon, None);
    assert!(info.disconnect_reason_html.is_some());

    let mut cleared = report("10.0.0.4", 2, Some(99));
    cleared.extra = Some(ServerExtra {
        is_online_mode: true,
        disconnect_reason_json: None,
    });
    persistence::persist_updated(&db, cleared, "r5")
        .await
        .unwrap();
    let info = servers::load_info(&db, d).await.unwrap();
    assert_eq!(
        info.disconnect_reason_html, None,
        "stale kick reason is cleared"
    );
    assert_eq!(info.online, 2);
    assert!(info.license);

    let by_motd = servers::list(
        &db,
        ServerListRequest {
            query: Some("hello world".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(by_motd.servers.len(), 4, "MOTD search ignores color codes");

    let page = |sort, cursor: Option<String>| ServerListRequest {
        limit: 2,
        sort: Some(sort as i32),
        cursor,
        ..Default::default()
    };
    let first = servers::list(&db, page(ServerSort::PlayersDesc, None))
        .await
        .unwrap();
    assert_eq!(ips(&first), ["10.0.0.2", "10.0.0.3"]);
    let second = servers::list(
        &db,
        page(ServerSort::PlayersDesc, first.next_cursor.clone()),
    )
    .await
    .unwrap();
    assert_eq!(ips(&second), ["10.0.0.1", "10.0.0.4"]);

    let first = servers::list(&db, page(ServerSort::PingAsc, None))
        .await
        .unwrap();
    assert_eq!(ips(&first), ["10.0.0.2", "10.0.0.1"]);
    let second = servers::list(&db, page(ServerSort::PingAsc, first.next_cursor.clone()))
        .await
        .unwrap();
    assert_eq!(
        ips(&second),
        ["10.0.0.4", "10.0.0.3"],
        "null ping sorts last"
    );
    let third = servers::list(&db, page(ServerSort::PingAsc, second.next_cursor.clone()))
        .await
        .unwrap();
    assert!(third.servers.is_empty());

    let first = servers::list(&db, page(ServerSort::RecentlyUpdated, None))
        .await
        .unwrap();
    assert_eq!(first.servers[0].ip, "10.0.0.4");
    let second = servers::list(
        &db,
        page(ServerSort::RecentlyUpdated, first.next_cursor.clone()),
    )
    .await
    .unwrap();
    assert_eq!(second.servers.len(), 2);
    assert!(
        first
            .servers
            .iter()
            .all(|s| second.servers.iter().all(|t| t.id != s.id))
    );

    let filtered = servers::list(
        &db,
        ServerListRequest {
            min_players: Some(5),
            max_ping: Some(20),
            version: Some("paper".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(ips(&filtered), ["10.0.0.2"]);

    let wildcard = players::search(
        &db,
        PlayerSearchRequest {
            name_contains: Some("%_".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(wildcard.players.len(), 1);
    assert_eq!(wildcard.players[0].name, "100%_real");

    let summary = servers::summary(&db, a).await.unwrap();
    assert_eq!((summary.peak_online, summary.samples), (5, 1));
    assert_eq!(summary.known_players, 0);
    assert!(servers::summary(&db, -1).await.is_err());

    let body = ExportServersRequest {
        filters: None,
        max_rows: Some(3),
    };
    let chunks: Vec<_> = export::stream(db.clone(), body).unwrap().collect().await;
    let csv: String = chunks.into_iter().map(|c| c.unwrap().csv).collect();
    assert_eq!(csv.lines().count(), 4, "header plus three rows: {csv}");
    assert!(csv.starts_with("id,ip,port"));

    let stats = super::stats::get(&db).await.unwrap();
    assert_eq!(stats.total_servers, 4);
}

#[tokio::test]
async fn runtime_same_ip_reports_preserve_sibling_ports_and_share_favicons() {
    let database = TestDatabase::create();
    let db = DatabaseWrapper::establish(database.path());
    let ip = "192.0.2.17";
    let icon = "data:image/png;base64,AAAA";
    let mut first = report(ip, 2, None);
    first.favicon = Some(icon.into());
    let mut second = first.clone();
    second.port = 25566;

    let first_id = persistence::persist_discovered(&db, first.clone(), "discover-first")
        .await
        .unwrap()
        .unwrap();
    let second_id = persistence::persist_discovered(&db, second, "discover-second")
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first_id, second_id);
    for id in [first_id, second_id] {
        assert_eq!(
            servers::load_info(&db, id)
                .await
                .unwrap()
                .favicon
                .as_deref(),
            Some(icon)
        );
    }
    let stored_icons: i64 = select(sql::<diesel::sql_types::BigInt>(
        "(SELECT count(*) FROM icons)",
    ))
    .get_result(&mut database.connect())
    .unwrap();
    assert_eq!(stored_icons, 1);

    assert_eq!(
        persistence::persist_offline(&db, ip, None, "ambiguous-offline")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        persistence::persist_offline(&db, ip, Some(25566), "exact-offline")
            .await
            .unwrap(),
        Some(second_id)
    );
    first.players_online = 8;
    first.favicon = None;
    assert_eq!(
        persistence::persist_updated(&db, first, "first-update")
            .await
            .unwrap(),
        Some(first_id)
    );

    let a = servers::load_info(&db, first_id).await.unwrap();
    let b = servers::load_info(&db, second_id).await.unwrap();
    assert_eq!((a.port, a.online, a.favicon.as_deref()), (25565, 8, None));
    assert_eq!(
        (b.port, b.online, b.favicon.as_deref()),
        (25566, 2, Some(icon))
    );
    assert!(a.was_online);
    assert!(!b.was_online);
}

#[tokio::test]
async fn runtime_loader_evidence_is_nullable_and_comes_from_worker_status() {
    use proto::worker::LoaderEvidence;

    let database = TestDatabase::create();
    let db = DatabaseWrapper::establish(database.path());
    let mut report = report("127.0.0.1", 0, None);
    report.requires_mods = true;
    let id = crate::persistence::persist_discovered(&db, report.clone(), "loader-legacy")
        .await
        .unwrap()
        .unwrap();
    let legacy = servers::load_info(&db, id).await.unwrap();
    assert_eq!(legacy.loader_evidence, None);
    assert!(legacy.requires_mods);

    report.loader_evidence = Some(LoaderEvidence::VersionName as i32);
    crate::persistence::persist_discovered(&db, report.clone(), "loader-discovered")
        .await
        .unwrap();
    assert_eq!(
        servers::load_info(&db, id).await.unwrap().loader_evidence,
        report.loader_evidence
    );

    report.requires_mods = false;
    report.loader_evidence = Some(LoaderEvidence::Advertised as i32);
    crate::persistence::persist_updated(&db, report.clone(), "loader-updated")
        .await
        .unwrap();
    let advertised = servers::load_info(&db, id).await.unwrap();
    assert_eq!(advertised.loader_evidence, report.loader_evidence);
    assert!(!advertised.requires_mods);

    for (result_id, evidence, expected) in [
        ("loader-none", Some(LoaderEvidence::None as i32), Some(0)),
        ("loader-invalid", Some(99), None),
        ("loader-legacy-update", None, None),
    ] {
        report.loader_evidence = evidence;
        crate::persistence::persist_updated(&db, report.clone(), result_id)
            .await
            .unwrap();
        assert_eq!(
            servers::load_info(&db, id).await.unwrap().loader_evidence,
            expected
        );
    }

    report.loader_evidence = Some(LoaderEvidence::Advertised as i32);
    crate::persistence::persist_updated(&db, report.clone(), "loader-before-move")
        .await
        .unwrap();
    diesel_async::RunQueryDsl::execute(
        diesel::sql_query("UPDATE servers SET port = 25566 WHERE id = ?")
            .bind::<diesel::sql_types::Integer, _>(id),
        &mut db.conn().await.unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        servers::load_info(&db, id).await.unwrap().loader_evidence,
        None
    );
}
