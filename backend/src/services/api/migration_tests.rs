use diesel::{PgConnection, connection::SimpleConnection, migration::MigrationVersion, prelude::*};
use diesel_migrations::MigrationHarness;
use proto::api::ServerSnapshotsRequest;

use super::servers;
use crate::{MIGRATIONS, database::DatabaseWrapper, schema, test_database::TestDatabase};

fn migrate_through(conn: &mut PgConnection, version: &str) {
    for migration in conn.pending_migrations(MIGRATIONS).unwrap() {
        if conn.run_migration(&*migration).unwrap() == MigrationVersion::from(version) {
            return;
        }
    }
    panic!("migration {version} was not pending");
}

#[test]
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
fn runtime_migrates_duplicate_legacy_snapshots() {
    let database = TestDatabase::create();
    let mut conn = database.connect();
    migrate_through(&mut conn, "202603011641480000");
    conn.batch_execute(
        "INSERT INTO servers (ip, port, version_name, protocol, description, is_online_mode) VALUES
            ('192.0.2.1', 25565, 'Synthetic', 0, '{}', false),
            ('192.0.2.2', 25565, 'Synthetic', 0, '{}', false);
         INSERT INTO player_count_snapshots (id, server_id, recorded_at, players_online, players_max) VALUES
            (15, 1, '2026-03-01 01:00:00+00', 7, 10),
            (5, 1, '2026-03-01 01:00:00+00', 17, 100),
            (19, 2, '2026-03-01 01:00:00+00', 2, 20),
            (23, 1, '2026-03-01 02:00:00+00', 40001, 50001),
            (3, 1, '2026-03-01 01:00:00+00', 40000, 50000);",
    )
    .unwrap();

    conn.run_pending_migrations(MIGRATIONS)
        .expect("upgrade from before the March migration");

    use schema::player_count_snapshots::dsl::*;
    let counts = player_count_snapshots
        .order((server_id, recorded_at))
        .select((server_id, players_online, players_max))
        .load::<(i32, i16, i16)>(&mut conn)
        .unwrap();
    assert_eq!(counts, [(1, 7, 10), (1, i16::MAX, i16::MAX), (2, 2, 20)]);
    let duplicate = conn.batch_execute(
        "INSERT INTO player_count_snapshots (server_id, recorded_at, players_online, players_max)
         VALUES (1, '2026-03-01 01:00:00+00', 1, 1)",
    );
    assert!(matches!(
        duplicate,
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _
        ))
    ));
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
async fn runtime_repairs_snapshot_history_after_november_upgrade() {
    let database = TestDatabase::create();
    let mut conn = database.connect();
    migrate_through(&mut conn, "202607090100000000");
    conn.batch_execute(
        "INSERT INTO servers (ip, port, version_name, protocol, description, is_online_mode) VALUES
            ('192.0.2.1', 25565, 'Synthetic', 0, '{}', false),
            ('192.0.2.2', 25565, 'Synthetic', 0, '{}', false),
            ('192.0.2.3', 25565, 'Synthetic', 0, '{}', false);
         INSERT INTO player_count_snapshots (server_id, recorded_at, players_online, players_max) VALUES
            (1, '2026-11-01 03:00:00+00', -7, 100),
            (1, '2026-11-01 01:00:00+00', 8, -10),
            (1, '2026-11-01 02:00:00+00', 4, 12),
            (3, '2026-11-01 01:00:00+00', -7, -10);",
    )
    .unwrap();
    migrate_through(&mut conn, "202611090000000000");

    let db = DatabaseWrapper::establish(database.url());
    let before = servers::load_info(&db, "192.0.2.1").await.unwrap();
    assert_eq!((before.online, before.max), (0, 100));
    conn.batch_execute("UPDATE servers SET players_online = 6, players_max = 22 WHERE id = 1")
        .unwrap();
    conn.run_pending_migrations(MIGRATIONS)
        .expect("upgrade a database that already ran the November migration");

    let after = servers::load_info(&db, "192.0.2.1").await.unwrap();
    assert_eq!((after.online, after.max), (6, 22));
    let empty = servers::load_info(&db, "192.0.2.2").await.unwrap();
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
    let negative_only = servers::summary(&db, 3).await.unwrap();
    assert_eq!(
        (
            negative_only.peak_online,
            negative_only.avg_online,
            negative_only.samples
        ),
        (0, 0.0, 1)
    );
}
