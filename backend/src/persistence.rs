use std::time::Duration;

use crate::{
    models::{
        players::PlayerInsert,
        servers::{ServerExtraUpdate, ServerInsert, ServerModelMini, ServerUpdate},
    },
    sanitize::{CleanReport, clean_ip},
    schema,
    server_filters::ServerFilters,
};
use chrono::Utc;
use diesel::{
    dsl::insert_into,
    pg::Pg,
    prelude::*,
    sql_types::{Bool, Integer, SmallInt},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use proto::worker::ServerReport;

use crate::database::DatabaseWrapper;

pub type DbResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const PRUNE_SQL: &str = "DELETE FROM player_count_snapshots \
     WHERE server_id = $1 \
     AND recorded_at < ( \
         SELECT recorded_at FROM player_count_snapshots \
         WHERE server_id = $1 \
         ORDER BY recorded_at DESC \
         LIMIT 1 OFFSET 99 \
     )";

// Must exceed the worker outbox MAX_AGE (24h) so a replay is always recognised.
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

// An empty id opts out of idempotency and is never written to the ledger.
async fn claim_result(conn: &mut AsyncPgConnection, result_id: &str) -> QueryResult<bool> {
    if result_id.is_empty() {
        return Ok(true);
    }
    let inserted = insert_into(schema::processed_results::table)
        .values(schema::processed_results::result_id.eq(result_id))
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    Ok(inserted == 1)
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
    let conn: &mut AsyncPgConnection = &mut conn;
    let server_id = conn
        .transaction::<Option<i32>, diesel::result::Error, _>(async |conn| {
            if !claim_result(conn, result_id).await? {
                return Ok(None);
            }

            let (is_online_mode, disconnect_reason) = match &report.extra {
                Some(e) => (e.is_online_mode, e.disconnect_reason.clone()),
                None => (false, None),
            };

            let server_insert = ServerInsert {
                ip: &report.ip,
                port,
                version_name: &report.version_name,
                protocol,
                description: &report.description,
                motd: &report.motd,
                is_online_mode,
                disconnect_reason,
                requires_mods,
                favicon: report.favicon,
                ping,
                players_online: report.players_online,
                players_max: report.players_max,
            };

            let server_id: i32 = insert_into(schema::servers::table)
                .values(&server_insert)
                .on_conflict(schema::servers::ip)
                .do_update()
                .set((
                    schema::servers::updated_at.eq(Utc::now()),
                    schema::servers::is_online.eq(true),
                    schema::servers::favicon.eq(report.favicon),
                    schema::servers::players_online.eq(report.players_online),
                    schema::servers::players_max.eq(report.players_max),
                ))
                .returning(schema::servers::id)
                .get_result(conn)
                .await?;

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
    protocol: i32,
    requires_mods: bool,
    ping: Option<i64>,
    result_id: &str,
) -> DbResult<Option<i32>> {
    let mut conn = db.conn().await?;
    let conn: &mut AsyncPgConnection = &mut conn;
    let server_id = conn
        .transaction::<Option<i32>, diesel::result::Error, _>(async |conn| {
            if !claim_result(conn, result_id).await? {
                return Ok(None);
            }

            let server_change = ServerUpdate {
                version_name: &report.version_name,
                protocol,
                description: &report.description,
                motd: &report.motd,
                updated_at: Utc::now(),
                is_online: true,
                requires_mods,
                favicon: report.favicon,
                ping,
                players_online: report.players_online,
                players_max: report.players_max,
            };

            let Some(server_id) = diesel::update(schema::servers::table)
                .filter(schema::servers::ip.eq(&report.ip))
                .set(server_change)
                .returning(schema::servers::id)
                .get_result::<i32>(conn)
                .await
                .optional()?
            else {
                return Ok(None);
            };

            if let Some(extra) = &report.extra {
                diesel::update(schema::servers::table)
                    .filter(schema::servers::id.eq(server_id))
                    .set(ServerExtraUpdate {
                        is_online_mode: extra.is_online_mode,
                        disconnect_reason: extra.disconnect_reason.clone(),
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
    result_id: &str,
) -> DbResult<Option<i32>> {
    let ip = clean_ip(ip);
    with_retry(|| offline_txn(db, &ip, result_id)).await
}

async fn offline_txn(db: &DatabaseWrapper, ip: &str, result_id: &str) -> DbResult<Option<i32>> {
    let mut conn = db.conn().await?;
    let conn: &mut AsyncPgConnection = &mut conn;
    let id = conn
        .transaction::<Option<i32>, diesel::result::Error, _>(async |conn| {
            if !claim_result(conn, result_id).await? {
                return Ok(None);
            }
            diesel::update(schema::servers::table)
                .filter(schema::servers::ip.eq(ip))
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
    conn: &mut AsyncPgConnection,
    server_id: i32,
    report: &CleanReport<'_>,
    update_last_seen: bool,
) -> QueryResult<()> {
    diesel::sql_query(
        "INSERT INTO player_count_snapshots (server_id, players_online, players_max, recorded_at)
         VALUES ($1, $2, $3, GREATEST(clock_timestamp(), (
             SELECT MAX(recorded_at) + INTERVAL '1 microsecond'
             FROM player_count_snapshots WHERE server_id = $1
         )))",
    )
    .bind::<Integer, _>(server_id)
    .bind::<SmallInt, _>(report.players_online)
    .bind::<SmallInt, _>(report.players_max)
    .execute(conn)
    .await?;

    diesel::sql_query(PRUNE_SQL)
        .bind::<Integer, _>(server_id)
        .execute(conn)
        .await?;

    if report.player_names.is_empty() {
        return Ok(());
    }
    let inserts: Vec<PlayerInsert> = report
        .player_names
        .iter()
        .map(|n| PlayerInsert { server_id, name: n })
        .collect();

    if update_last_seen {
        insert_into(schema::players::table)
            .values(inserts)
            .on_conflict((schema::players::server_id, schema::players::name))
            .do_update()
            .set(schema::players::last_seen_at.eq(Utc::now()))
            .execute(conn)
            .await?;
    } else {
        insert_into(schema::players::table)
            .values(inserts)
            .on_conflict_do_nothing()
            .execute(conn)
            .await?;
    }

    Ok(())
}

pub async fn prune_processed_results(db: &DatabaseWrapper) -> DbResult<usize> {
    let mut conn = db.conn().await?;
    let cutoff = Utc::now() - chrono::Duration::hours(PROCESSED_RETENTION_HOURS);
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

    let cursor_filter: Box<dyn BoxableExpression<_, Pg, SqlType = Bool>> = match after_id {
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
        .select((schema::servers::ip, schema::servers::port))
        .first::<(String, i32)>(&mut conn)
        .await
        .optional()?;
    Ok(row)
}
