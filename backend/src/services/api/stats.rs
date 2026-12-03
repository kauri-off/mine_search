#![allow(clippy::redundant_field_names)]

use diesel::{
    dsl::sql,
    prelude::*,
    sql_types::{BigInt, Double, Nullable},
};
use diesel_async::RunQueryDsl;
use proto::api::{StatsResponse, VersionStat};
use tonic::Status;

use super::{conn, db_err};
use crate::{database::DatabaseWrapper, schema::servers};

const BYTES_PER_MB: f64 = 1_048_576.0;

#[derive(QueryableByName)]
struct ServerAgg {
    #[diesel(sql_type = BigInt)]
    total: i64,
    #[diesel(sql_type = BigInt)]
    cracked: i64,
    #[diesel(sql_type = BigInt)]
    online: i64,
    #[diesel(sql_type = BigInt)]
    crashed: i64,
    #[diesel(sql_type = BigInt)]
    mod_required: i64,
    #[diesel(sql_type = BigInt)]
    spoofable: i64,
    #[diesel(sql_type = Nullable<Double>)]
    avg_ping: Option<f64>,
    #[diesel(sql_type = BigInt)]
    favicon_bytes: i64,
}

#[derive(QueryableByName)]
struct PlayerAgg {
    #[diesel(sql_type = BigInt)]
    total: i64,
    #[diesel(sql_type = BigInt)]
    admin: i64,
}

pub async fn get(db: &DatabaseWrapper) -> Result<StatsResponse, Status> {
    let mut conn = conn(db).await?;

    let server_agg: ServerAgg = diesel::sql_query(
        "SELECT \
            count(*) AS total, \
            count(*) FILTER (WHERE NOT is_online_mode) AS cracked, \
            count(*) FILTER (WHERE is_online) AS online, \
            count(*) FILTER (WHERE is_crashed) AS crashed, \
            count(*) FILTER (WHERE requires_mods) AS mod_required, \
            count(*) FILTER (WHERE join_status = 'spoofable') AS spoofable, \
            AVG(ping) AS avg_ping, \
            (SELECT COALESCE(SUM(octet_length(favicon)), 0) FROM icons) AS favicon_bytes \
         FROM servers WHERE NOT development_only",
    )
    .get_result(&mut conn)
    .await
    .map_err(|e| db_err("server stats", e))?;

    let player_agg: PlayerAgg = diesel::sql_query(
        "SELECT count(*) AS total, \
                count(*) FILTER (WHERE status = 'admin') AS admin \
         FROM players JOIN servers ON servers.id = players.server_id
         WHERE NOT permission_only AND NOT development_only",
    )
    .get_result(&mut conn)
    .await
    .map_err(|e| db_err("player stats", e))?;

    let version_rows = servers::table
        .filter(servers::development_only.eq(false))
        .group_by(servers::version_name)
        .select((servers::version_name, diesel::dsl::count_star()))
        .order(diesel::dsl::count_star().desc())
        .limit(10)
        .load::<(String, i64)>(&mut conn)
        .await
        .map_err(|e| db_err("versions", e))?;

    let db_size_bytes = diesel::select(sql::<BigInt>(
        "(SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size())",
    ))
    .get_result::<i64>(&mut conn)
    .await
    .map_err(|e| db_err("db size", e))?;

    Ok(StatsResponse {
        total_servers: server_agg.total,
        cracked_servers: server_agg.cracked,
        online_servers: server_agg.online,
        crashed_servers: server_agg.crashed,
        mod_required_servers: server_agg.mod_required,
        spoofable_servers: server_agg.spoofable,
        total_players: player_agg.total,
        admin_players: player_agg.admin,
        avg_ping: server_agg.avg_ping,
        version_distribution: version_rows
            .into_iter()
            .map(|(version, count)| VersionStat { version, count })
            .collect(),
        db_size_mb: db_size_bytes as f64 / BYTES_PER_MB,
        favicon_size_mb: server_agg.favicon_bytes as f64 / BYTES_PER_MB,
    })
}
