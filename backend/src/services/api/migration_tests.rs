use diesel::{connection::SimpleConnection, prelude::*};
use proto::api::ServerSnapshotsRequest;

use super::servers;
use crate::{database::DatabaseWrapper, schema, test_database::TestDatabase};

#[test]
fn runtime_sqlite_catalog_enforces_snapshot_constraints_and_cascades() {
    let database = TestDatabase::create();
    let mut conn = database.connect();
    conn.batch_execute(
        "INSERT INTO servers (id, ip, port, version_name, protocol, description, is_online_mode,
                              requires_mods, created_at, updated_at)
         VALUES (1, '192.0.2.1', 25565, 'Synthetic', 0, '{}', FALSE, FALSE, 10, 10);
         INSERT INTO player_count_snapshots (server_id, recorded_at, players_online, players_max)
         VALUES (1, 10, 7, 100);",
    )
    .unwrap();

    for (row, kind) in [
        (
            "(1, 10, 3, 10)",
            diesel::result::DatabaseErrorKind::UniqueViolation,
        ),
        (
            "(1, 11, -1, 10)",
            diesel::result::DatabaseErrorKind::CheckViolation,
        ),
        (
            "(2, 11, 3, 10)",
            diesel::result::DatabaseErrorKind::ForeignKeyViolation,
        ),
    ] {
        let insertion = conn.batch_execute(&format!(
            "INSERT INTO player_count_snapshots (server_id, recorded_at, players_online, players_max)
             VALUES {row}"
        ));
        assert!(
            matches!(insertion, Err(diesel::result::Error::DatabaseError(actual, _)) if actual == kind)
        );
    }
    conn.batch_execute("DELETE FROM servers WHERE id = 1")
        .unwrap();
    let remaining = schema::player_count_snapshots::table
        .count()
        .get_result::<i64>(&mut conn)
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn runtime_migrations_preserve_history_and_catalog_counts_after_reopen() {
    let database = TestDatabase::create();
    database.connect().batch_execute(
        "INSERT INTO servers (id, ip, port, version_name, protocol, description, is_online_mode,
                              requires_mods, created_at, updated_at, players_online, players_max)
         VALUES (1, '192.0.2.1', 25565, 'Synthetic', 0, '{}', FALSE, FALSE, 1793494800000000, 1793502000000000, 6, 22),
                (2, '192.0.2.2', 25565, 'Synthetic', 0, '{}', FALSE, FALSE, 1793494800000000, 1793494800000000, 0, 0),
                (3, '192.0.2.3', 25565, 'Synthetic', 0, '{}', FALSE, FALSE, 1793494800000000, 1793494800000000, 0, 0);
         INSERT INTO player_count_snapshots (server_id, recorded_at, players_online, players_max)
         VALUES (1, 1793502000000000, 0, 100),
                (1, 1793494800000000, 8, 0),
                (1, 1793498400000000, 4, 12),
                (3, 1793494800000000, 0, 0);",
    )
    .unwrap();
    DatabaseWrapper::migrate(database.path()).unwrap();

    let db = DatabaseWrapper::establish(database.path());
    let after = servers::load_info(&db, 1).await.unwrap();
    assert_eq!((after.online, after.max), (6, 22));
    let empty = servers::load_info(&db, 2).await.unwrap();
    assert_eq!((empty.online, empty.max), (0, 0));

    let history = servers::snapshots(
        &db,
        ServerSnapshotsRequest {
            server_id: 1,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let samples: Vec<_> = history
        .snapshots
        .iter()
        .map(|s| (s.recorded_at.as_str(), s.players_online, s.players_max))
        .collect();
    assert_eq!(
        samples,
        [
            ("2026-11-01T03:00:00+00:00", 0, 100),
            ("2026-11-01T02:00:00+00:00", 4, 12),
            ("2026-11-01T01:00:00+00:00", 8, 0),
        ]
    );

    let summary = servers::summary(&db, 1).await.unwrap();
    assert_eq!(
        (summary.peak_online, summary.avg_online, summary.samples),
        (8, 4.0, 3)
    );
    assert_eq!(
        summary.first_sample_at.as_deref(),
        Some("2026-11-01T01:00:00+00:00")
    );
    assert_eq!(
        summary.last_sample_at.as_deref(),
        Some("2026-11-01T03:00:00+00:00")
    );
    let empty = servers::summary(&db, 2).await.unwrap();
    assert_eq!(
        (empty.peak_online, empty.avg_online, empty.samples),
        (0, 0.0, 0)
    );
    assert_eq!((empty.first_sample_at, empty.last_sample_at), (None, None));
    let zero = servers::summary(&db, 3).await.unwrap();
    assert_eq!(
        (zero.peak_online, zero.avg_online, zero.samples),
        (0, 0.0, 1)
    );
}

#[tokio::test]
async fn forward_upgrade_from_advanced_migration_keeps_catalog_ids_and_address_scoped_evidence() {
    use diesel::{dsl::sql, select, sql_types::Bool};
    use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
    use proto::api::{
        AdvancedLoginOutcome, AdvancedWhitelistEvidence, PlayerSearchRequest, ServerListRequest,
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("catalog.sqlite3");
    let path = path.to_str().unwrap();
    let mut conn = DatabaseWrapper::open_connection(path).unwrap();
    const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");
    let migrations = conn.pending_migrations(MIGRATIONS).unwrap();
    for migration in migrations.iter().take(2) {
        conn.run_migration(migration).unwrap();
    }
    assert_eq!(
        conn.applied_migrations().unwrap()[0].to_string(),
        "202612030000000000"
    );
    conn.batch_execute(
        "INSERT INTO servers (id, ip, port, version_name, protocol, description, is_online_mode,
                              requires_mods, created_at, updated_at, development_only, loader_evidence)
         VALUES (17, '192.0.2.17', 25565, '', 0, '{}', FALSE, FALSE, 10, 10, TRUE, 2),
                (24, '192.0.2.24', 25565, 'Vanilla', 767, '{}', FALSE, FALSE, 10, 10, FALSE, NULL);
         INSERT INTO advanced_queue (id, server_id, version_name) VALUES (9, 17, 'Version from probe');
         INSERT INTO advanced_checks (id, enrollment_id, checked_at, protocol, known_profile, fresh_profile, whitelist_evidence)
         VALUES (7, 9, 100, 767, 1, 2, 1), (12, 9, 110, NULL, 5, 5, 0);
         INSERT INTO players (id, server_id, name, status, last_seen_at, permission_only,
                              manual_permission_level, observed_permission_level, observed_at)
         VALUES (33, 17, 'MineSearchKnown', 'admin', 80, FALSE, 4, 0, 100),
                (37, 17, 'MineSearchFresh', 'none', 80, TRUE, NULL, 2, 95),
                (38, 24, 'MineSearchKnown', 'none', 80, TRUE, NULL, 3, 100),
                (39, 24, 'MineSearchFresh', 'none', 80, TRUE, 4, NULL, NULL);",
    )
    .unwrap();
    drop(conn);
    DatabaseWrapper::migrate(path).unwrap();
    let db = DatabaseWrapper::establish(path);
    let list = servers::list(&db, ServerListRequest::default())
        .await
        .unwrap();
    assert_eq!(
        list.servers.iter().map(|s| s.id).collect::<Vec<_>>(),
        [24, 17]
    );
    let former_stand = servers::load_info(&db, 17).await.unwrap();
    assert_eq!(former_stand.loader_evidence, Some(2));
    assert_eq!(former_stand.version_name, "Version from probe");
    assert_eq!(former_stand.protocol, 767);

    let summary = servers::summary(&db, 17).await.unwrap();
    assert_eq!((summary.known_players, summary.admin_players), (1, 1));
    let evidence = summary.advanced_ping.unwrap();
    assert_eq!(evidence.vanilla_entry(), AdvancedLoginOutcome::EnteredPlay);
    assert_eq!(
        evidence.whitelist_evidence(),
        AdvancedWhitelistEvidence::KnownEnteredFreshRefused
    );
    let roster = super::players::list(&db, 17).await.unwrap();
    assert_eq!((roster.players.len(), roster.players[0].id), (1, 33));
    assert_eq!(
        roster
            .probe_profiles
            .iter()
            .map(|p| (p.name.as_str(), p.permission_level))
            .collect::<Vec<_>>(),
        [("MineSearchFresh", Some(2)), ("MineSearchKnown", Some(0))]
    );
    let unenrolled = super::players::list(&db, 24).await.unwrap();
    assert!(unenrolled.players.is_empty());
    assert_eq!(unenrolled.probe_profiles.len(), 1);
    assert_eq!(unenrolled.probe_profiles[0].permission_level, Some(3));

    let search = super::players::search(
        &db,
        PlayerSearchRequest {
            name_contains: Some("MineSearch".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        search.players.iter().map(|p| p.id).collect::<Vec<_>>(),
        [33]
    );
    assert_eq!(super::stats::get(&db).await.unwrap().total_players, 1);

    let mut conn = DatabaseWrapper::open_connection(path).unwrap();
    let has_obsolete_schema = select(sql::<Bool>(
        "EXISTS (SELECT 1 FROM sqlite_schema WHERE name IN ('advanced_queue', 'advanced_checks'))
         OR EXISTS (SELECT 1 FROM pragma_table_info('servers') WHERE name = 'development_only')
         OR EXISTS (SELECT 1 FROM pragma_table_info('players')
             WHERE name IN ('permission_only', 'manual_permission_level', 'observed_permission_level', 'observed_at'))",
    ));
    assert!(!has_obsolete_schema.get_result::<bool>(&mut conn).unwrap());
    assert_eq!(
        schema::server_probe_checks::table
            .select((
                schema::server_probe_checks::id,
                schema::server_probe_checks::server_id,
                schema::server_probe_checks::checked_at,
                schema::server_probe_checks::version_name
            ))
            .order(schema::server_probe_checks::id)
            .load::<(i64, i32, i64, Option<String>)>(&mut conn)
            .unwrap(),
        [
            (7, 17, 100, None),
            (12, 17, 110, Some("Version from probe".into()))
        ],
    );

    conn.batch_execute(
        "WITH RECURSIVE retry(n) AS (VALUES(120) UNION ALL SELECT n + 1 FROM retry WHERE n < 150)
         INSERT INTO server_probe_checks (server_id, started_at, checked_at, known_profile, fresh_profile, whitelist_evidence)
         SELECT 17, n, n, 5, 6, 0 FROM retry;"
    ).unwrap();
    assert_eq!(
        servers::summary(&db, 17).await.unwrap().advanced_ping,
        Some(evidence)
    );
    assert_eq!(
        schema::server_probe_checks::table
            .count()
            .get_result::<i64>(&mut conn)
            .unwrap(),
        21
    );

    conn.batch_execute(
        "INSERT INTO server_probe_checks (server_id, started_at, checked_at, known_profile, fresh_profile, whitelist_evidence)
         VALUES (17, 151, 151, 5, 2, 0), (17, 152, 152, 3, 3, 0), (17, 153, 153, 3, 5, 0);",
    ).unwrap();
    let closed = servers::summary(&db, 17)
        .await
        .unwrap()
        .advanced_ping
        .unwrap();
    assert_eq!(
        closed.vanilla_entry(),
        AdvancedLoginOutcome::AuthenticationRequired
    );
    assert_eq!(
        closed.whitelist_evidence(),
        AdvancedWhitelistEvidence::Unknown
    );

    conn.batch_execute("UPDATE servers SET port = 25566 WHERE id = 17; UPDATE servers SET port = 25565 WHERE id = 17;").unwrap();
    assert!(
        servers::summary(&db, 17)
            .await
            .unwrap()
            .advanced_ping
            .is_none()
    );
    assert!(
        super::players::list(&db, 17)
            .await
            .unwrap()
            .probe_profiles
            .is_empty()
    );
    assert_eq!(
        super::players::list(&db, 17).await.unwrap().players[0].id,
        33
    );
    assert_eq!(
        super::players::list(&db, 24)
            .await
            .unwrap()
            .probe_profiles
            .len(),
        1
    );
}
