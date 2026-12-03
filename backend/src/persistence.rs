use std::time::Duration;

use crate::{
    database::SqliteDb,
    models::servers::{ServerExtraUpdate, ServerInsert, ServerModelMini, ServerUpdate},
    sanitize::{CleanReport, clean_ip},
    schema,
    server_filters::ServerFilters,
};
use chrono::Utc;
use diesel::{
    dsl::insert_into,
    dsl::{exists, not},
    prelude::*,
    result::{DatabaseErrorKind, Error},
    sql_types::{BigInt, Bool, Integer, Text},
    sqlite::Sqlite,
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use proto::worker::ServerReport;
use sha2::{Digest, Sha256};

use crate::database::DatabaseWrapper;

pub type DbResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const PRUNE_SQL: &str = "DELETE FROM player_count_snapshots \
     WHERE server_id = ?1 \
     AND recorded_at < ( \
         SELECT recorded_at FROM player_count_snapshots \
         WHERE server_id = ?1 \
         ORDER BY recorded_at DESC \
         LIMIT 1 OFFSET 99 \
     )";

// See docs/adr/0006-durable-worker-results.md#delivery-and-acknowledgment
const PROCESSED_RETENTION_HOURS: i64 = 48;

const RETRY_ATTEMPTS: usize = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(100);

async fn with_retry<F, Fut, T>(mut op: F) -> DbResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = DbResult<T>>,
{
    let mut delay = RETRY_BASE_DELAY;
    let mut attempt = 1;
    loop {
        match op().await {
            Ok(v) => return Ok(v),
            Err(e) if attempt < RETRY_ATTEMPTS => {
                tracing::warn!(
                    "db write failed (attempt {attempt}/{RETRY_ATTEMPTS}): {e}; retrying"
                );
                tokio::time::sleep(delay).await;
                delay *= 2;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

async fn claim_result(conn: &mut SqliteDb, result_id: &str) -> QueryResult<bool> {
    let inserted = insert_into(schema::processed_results::table)
        .values((
            schema::processed_results::result_id.eq(result_id),
            schema::processed_results::processed_at.eq(now_micros()),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    Ok(inserted == 1)
}

pub(crate) fn now_micros() -> i64 {
    Utc::now().timestamp_micros()
}

pub async fn store_icon(conn: &mut SqliteDb, favicon: &str) -> QueryResult<i64> {
    use schema::icons::dsl as icons;
    let digest = Sha256::digest(favicon.as_bytes());
    insert_into(icons::icons)
        .values((icons::digest.eq(&digest[..]), icons::favicon.eq(favicon)))
        .on_conflict(icons::digest)
        .do_nothing()
        .execute(conn)
        .await?;
    let (id, matches) = icons::icons
        .filter(icons::digest.eq(&digest[..]))
        .select((icons::id, icons::favicon.eq(favicon)))
        .first::<(i64, bool)>(conn)
        .await?;
    if !matches {
        return Err(Error::DatabaseError(
            DatabaseErrorKind::CheckViolation,
            Box::new("favicon SHA-256 collision".to_owned()),
        ));
    }
    Ok(id)
}

pub async fn prune_icon(conn: &mut SqliteDb, id: Option<i64>) -> QueryResult<()> {
    use schema::{icons, servers};
    if let Some(id) = id {
        diesel::delete(icons::table.find(id).filter(not(exists(
            servers::table.filter(servers::icon_id.eq(Some(id))),
        ))))
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn persist_discovered(
    db: &DatabaseWrapper,
    report: ServerReport,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let clean = CleanReport::from(&report);
    with_retry(|| {
        discovered_txn(
            db,
            &clean,
            report.port,
            report.protocol,
            report.requires_mods,
            report.ping,
            result_id,
        )
    })
    .await
}

async fn discovered_txn(
    db: &DatabaseWrapper,
    report: &CleanReport<'_>,
    port: i32,
    protocol: i32,
    requires_mods: bool,
    ping: Option<i64>,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let mut conn = db.conn().await?;
    let conn: &mut SqliteDb = &mut conn;
    let server_id = conn
        .transaction::<Option<i32>, diesel::result::Error, _>(async |conn| {
            if !claim_result(conn, result_id).await? {
                return Ok(None);
            }

            let (is_online_mode, disconnect_reason) = match &report.extra {
                Some(e) => (
                    e.is_online_mode,
                    e.disconnect_reason.as_ref().map(ToString::to_string),
                ),
                None => (false, None),
            };

            use schema::servers;
            let existing = servers::table
                .filter(servers::ip.eq(&report.ip).and(servers::port.eq(port)))
                .select((servers::icon_id, servers::development_only))
                .first::<(Option<i64>, bool)>(conn)
                .await
                .optional()?;
            let old_icon = match existing {
                Some((_, true)) => return Ok(None),
                Some((icon_id, false)) => icon_id,
                None => None,
            };
            let icon_id = match report.favicon {
                Some(favicon) => Some(store_icon(conn, favicon).await?),
                None => None,
            };
            let now = now_micros();
            let description = report.description.to_string();
            let server_insert = ServerInsert {
                ip: &report.ip,
                created_at: now,
                updated_at: now,
                port,
                version_name: &report.version_name,
                protocol,
                description: &description,
                motd: &report.motd,
                is_online_mode,
                disconnect_reason,
                requires_mods,
                loader_evidence: report.loader_evidence,
                icon_id,
                ping,
                players_online: i32::from(report.players_online),
                players_max: i32::from(report.players_max),
            };

            let server_id: i32 = insert_into(schema::servers::table)
                .values(&server_insert)
                .on_conflict((schema::servers::ip, schema::servers::port))
                .do_update()
                .set((
                    schema::servers::updated_at.eq(now),
                    schema::servers::is_online.eq(true),
                    schema::servers::icon_id.eq(icon_id),
                    schema::servers::loader_evidence.eq(report.loader_evidence),
                    schema::servers::players_online.eq(i32::from(report.players_online)),
                    schema::servers::players_max.eq(i32::from(report.players_max)),
                ))
                .returning(schema::servers::id)
                .get_result(conn)
                .await?;

            if old_icon != icon_id {
                prune_icon(conn, old_icon).await?;
            }
            write_snapshot_and_players(conn, server_id, report, false).await?;
            Ok(Some(server_id))
        })
        .await?;
    Ok(server_id)
}

pub async fn persist_updated(
    db: &DatabaseWrapper,
    report: ServerReport,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let clean = CleanReport::from(&report);
    with_retry(|| {
        updated_txn(
            db,
            &clean,
            report.port,
            report.protocol,
            report.requires_mods,
            report.ping,
            result_id,
        )
    })
    .await
}

async fn updated_txn(
    db: &DatabaseWrapper,
    report: &CleanReport<'_>,
    port: i32,
    protocol: i32,
    requires_mods: bool,
    ping: Option<i64>,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let mut conn = db.conn().await?;
    let conn: &mut SqliteDb = &mut conn;
    let server_id = conn
        .transaction::<Option<i32>, diesel::result::Error, _>(async |conn| {
            if !claim_result(conn, result_id).await? {
                return Ok(None);
            }

            let target = schema::servers::table
                .filter(schema::servers::ip.eq(&report.ip))
                .filter(schema::servers::port.eq(port))
                .filter(schema::servers::development_only.eq(false));
            let Some(old_icon) = target
                .select(schema::servers::icon_id)
                .first::<Option<i64>>(conn)
                .await
                .optional()?
            else {
                return Ok(None);
            };
            let icon_id = match report.favicon {
                Some(favicon) => Some(store_icon(conn, favicon).await?),
                None => None,
            };
            let description = report.description.to_string();
            let server_change = ServerUpdate {
                version_name: &report.version_name,
                protocol,
                description: &description,
                motd: &report.motd,
                updated_at: now_micros(),
                is_online: true,
                requires_mods,
                loader_evidence: report.loader_evidence,
                icon_id,
                ping,
                players_online: i32::from(report.players_online),
                players_max: i32::from(report.players_max),
            };

            let server_id = diesel::update(target)
                .set(server_change)
                .returning(schema::servers::id)
                .get_result::<i32>(conn)
                .await?;
            if old_icon != icon_id {
                prune_icon(conn, old_icon).await?;
            }

            if let Some(extra) = &report.extra {
                diesel::update(schema::servers::table)
                    .filter(schema::servers::id.eq(server_id))
                    .set(ServerExtraUpdate {
                        is_online_mode: extra.is_online_mode,
                        disconnect_reason: extra
                            .disconnect_reason
                            .as_ref()
                            .map(ToString::to_string),
                    })
                    .execute(conn)
                    .await?;
            }

            write_snapshot_and_players(conn, server_id, report, true).await?;
            Ok(Some(server_id))
        })
        .await?;
    Ok(server_id)
}

pub async fn persist_offline(
    db: &DatabaseWrapper,
    ip: &str,
    port: Option<i32>,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let ip = clean_ip(ip);
    with_retry(|| offline_txn(db, &ip, port, result_id)).await
}

async fn offline_txn(
    db: &DatabaseWrapper,
    ip: &str,
    port: Option<i32>,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let mut conn = db.conn().await?;
    let conn: &mut SqliteDb = &mut conn;
    let id = conn
        .transaction::<Option<i32>, diesel::result::Error, _>(async |conn| {
            if !claim_result(conn, result_id).await? {
                return Ok(None);
            }
            use schema::servers;
            let mut candidates = servers::table
                .filter(servers::ip.eq(ip))
                .filter(servers::development_only.eq(false))
                .into_boxed();
            if let Some(port) = port {
                candidates = candidates.filter(servers::port.eq(port));
            }
            let ids = candidates
                .select(servers::id)
                .limit(2)
                .load::<i32>(conn)
                .await?;
            let [id] = ids.as_slice() else {
                return Ok(None);
            };
            diesel::update(servers::table.find(*id))
                .set(schema::servers::is_online.eq(false))
                .returning(schema::servers::id)
                .get_result::<i32>(conn)
                .await
                .optional()
        })
        .await?;
    Ok(id)
}

async fn write_snapshot_and_players(
    conn: &mut SqliteDb,
    server_id: i32,
    report: &CleanReport<'_>,
    update_last_seen: bool,
) -> QueryResult<()> {
    diesel::sql_query(
        "INSERT INTO player_count_snapshots (server_id, players_online, players_max, recorded_at)
         VALUES (?1, ?2, ?3, max(?4, coalesce((
             SELECT max(recorded_at) + 1
             FROM player_count_snapshots WHERE server_id = ?1
         ), ?4)))",
    )
    .bind::<Integer, _>(server_id)
    .bind::<Integer, _>(i32::from(report.players_online))
    .bind::<Integer, _>(i32::from(report.players_max))
    .bind::<BigInt, _>(now_micros())
    .execute(conn)
    .await?;

    diesel::sql_query(PRUNE_SQL)
        .bind::<Integer, _>(server_id)
        .execute(conn)
        .await?;

    if report.player_names.is_empty() {
        return Ok(());
    }
    let names = serde_json::to_string(&report.player_names)
        .map_err(|error| Error::SerializationError(Box::new(error)))?;
    diesel::sql_query(
        "INSERT INTO players (server_id, name, last_seen_at)
         SELECT ?1, value, ?2 FROM json_each(?3) WHERE true
         ON CONFLICT(server_id, name) DO UPDATE
         SET last_seen_at = excluded.last_seen_at, permission_only = FALSE
         WHERE ?4 OR players.permission_only",
    )
    .bind::<Integer, _>(server_id)
    .bind::<BigInt, _>(now_micros())
    .bind::<Text, _>(names)
    .bind::<Bool, _>(update_last_seen)
    .execute(conn)
    .await?;

    Ok(())
}

pub async fn prune_processed_results(db: &DatabaseWrapper) -> DbResult<usize> {
    let mut conn = db.conn().await?;
    let cutoff =
        (Utc::now() - chrono::Duration::hours(PROCESSED_RETENTION_HOURS)).timestamp_micros();
    let n = diesel::delete(
        schema::processed_results::table.filter(schema::processed_results::processed_at.lt(cutoff)),
    )
    .execute(&mut conn)
    .await?;
    Ok(n)
}

pub async fn count_update_targets(db: &DatabaseWrapper, filters: &ServerFilters) -> DbResult<i64> {
    let mut conn = db.conn().await?;
    let n: i64 = crate::apply_server_filters!(schema::servers::table, filters)
        .count()
        .get_result(&mut conn)
        .await?;
    Ok(n)
}

pub async fn fetch_update_targets_batch(
    db: &DatabaseWrapper,
    filters: &ServerFilters,
    after_id: Option<i32>,
    limit: i64,
) -> DbResult<Vec<ServerModelMini>> {
    let mut conn = db.conn().await?;

    let cursor_filter: Box<dyn BoxableExpression<_, Sqlite, SqlType = Bool>> = match after_id {
        Some(id) => Box::new(schema::servers::id.gt(id)),
        None => Box::new(diesel::dsl::sql::<Bool>("TRUE")),
    };

    let servers: Vec<ServerModelMini> =
        crate::apply_server_filters!(schema::servers::table, filters)
            .filter(cursor_filter)
            .order(schema::servers::id.asc())
            .limit(limit)
            .select(ServerModelMini::as_select())
            .load(&mut conn)
            .await?;

    Ok(servers)
}

pub async fn server_addr_by_id(db: &DatabaseWrapper, id: i32) -> DbResult<Option<(String, i32)>> {
    let mut conn = db.conn().await?;
    let row = schema::servers::table
        .filter(schema::servers::id.eq(id))
        .filter(schema::servers::development_only.eq(false))
        .select((schema::servers::ip, schema::servers::port))
        .first::<(String, i32)>(&mut conn)
        .await
        .optional()?;
    Ok(row)
}
