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
