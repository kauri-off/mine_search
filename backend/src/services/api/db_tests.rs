use std::{sync::Arc, time::Duration};

use diesel::{
    Connection, PgConnection,
    connection::SimpleConnection,
    dsl::sql,
    select, sql_query,
    sql_types::{Bool, Integer},
};
use diesel_async::RunQueryDsl;
use diesel_migrations::MigrationHarness;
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
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
async fn runtime_snapshots_follow_report_write_order() {
    let database = TestDatabase::create();
    let mut blocker = database.connect();
    blocker.run_pending_migrations(crate::MIGRATIONS).unwrap();
    let db = DatabaseWrapper::establish(database.url());
    let ip = "192.0.2.1";
    let server_id = persistence::persist_discovered(&db, report(ip, 5, None), "initial")
        .await
        .unwrap()
        .unwrap();

    blocker
        .batch_execute("BEGIN; INSERT INTO processed_results (result_id) VALUES ('delayed');")
        .unwrap();
    let blocker_pid: i32 =
        diesel::RunQueryDsl::get_result(select(sql::<Integer>("pg_backend_pid()")), &mut blocker)
            .unwrap();
    let delayed = persistence::persist_updated(&db, report(ip, 17, None), "delayed");
    tokio::pin!(delayed);
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut observer = db.conn().await.unwrap();
        tokio::select! {
            result = &mut delayed => panic!("delayed report finished while its claim was blocked: {result:?}"),
            () = async {
                loop {
                    let waiting = select(sql::<Bool>(
                        "EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database()
                         AND ",
                    ).bind::<Integer, _>(blocker_pid).sql(" = ANY(pg_blocking_pids(pid)))"))
                        .get_result::<bool>(&mut observer)
                        .await
                        .unwrap();
                    if waiting {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(
                    persistence::persist_discovered(&db, report(ip, 11, None), "concurrent")
                        .await
                        .unwrap(),
                    Some(server_id)
                );
            } => {}
        }
        blocker.batch_execute("ROLLBACK").unwrap();
        assert_eq!(delayed.await.unwrap(), Some(server_id));
    })
    .await
    .expect("complete the reports in a controlled write order");

    let current = servers::load_info(&db, ip).await.unwrap();
    assert_eq!(current.online, 17);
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
    assert_eq!(counts, [current.online, 11, 5]);
}

// Runs only when TEST_DATABASE_URL points at a disposable Postgres.
#[tokio::test]
async fn persistence_and_queries_against_real_postgres() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("skipped: TEST_DATABASE_URL is not set");
        return;
    };
    let mut migrate = PgConnection::establish(&url).unwrap();
    migrate.run_pending_migrations(crate::MIGRATIONS).unwrap();
    drop(migrate);

    let db = Arc::new(DatabaseWrapper::establish(&url));
    let mut conn = db.conn().await.unwrap();
    sql_query("TRUNCATE servers, players, player_count_snapshots, processed_results CASCADE")
        .execute(&mut conn)
        .await
        .unwrap();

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
    persistence::persist_discovered(&db, report("10.0.0.2", 70_000, Some(10)), "r2")
        .await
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
    persistence::persist_discovered(&db, hostile, "r4")
        .await
        .unwrap()
        .expect("NUL input stored");

    let info = servers::load_info(&db, "10.0.0.2").await.unwrap();
    assert_eq!(info.online, i16::MAX as i32, "player count saturates");
    let info = servers::load_info(&db, "10.0.0.4").await.unwrap();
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
    let info = servers::load_info(&db, "10.0.0.4").await.unwrap();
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
