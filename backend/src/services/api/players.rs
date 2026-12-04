use diesel::{
    dsl::sql,
    prelude::*,
    sql_types::{Bool, Text},
    sqlite::Sqlite,
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use proto::api::{
    PlayerListResponse, PlayerSearchRequest, PlayerSearchResponse, PlayerSearchResult,
    ProbeProfile, UpdatePlayerRequest,
};
use tonic::Status;

use super::{
    conn,
    convert::{db_status, page_limit, player_info, proto_status, timestamp},
    db_err, require_affected,
};
use crate::{
    database::DatabaseWrapper,
    models::{
        players::{PlayerModel, PlayerUpdate},
        servers::ServerModelMini,
    },
    schema::{players, server_probe_profiles, servers},
    server_filters::trigram_query,
};

const DEFAULT_SEARCH_PAGE: i64 = 50;
const MAX_SEARCH_PAGE: i64 = 500;
pub(super) const MAX_SERVER_PLAYERS: i64 = 5000;

pub async fn list(db: &DatabaseWrapper, server_id: i32) -> Result<PlayerListResponse, Status> {
    let mut conn = conn(db).await?;
    conn.transaction::<_, diesel::result::Error, _>(async |conn| {
        let players = players::table
            .left_join(
                server_probe_profiles::table.on(server_probe_profiles::server_id
                    .eq(players::server_id)
                    .and(server_probe_profiles::name.eq(players::name))),
            )
            .filter(players::server_id.eq(server_id))
            .select((
                PlayerModel::as_select(),
                server_probe_profiles::permission_level.nullable(),
            ))
            .order(players::last_seen_at.desc())
            .limit(MAX_SERVER_PLAYERS)
            .load::<(PlayerModel, Option<i32>)>(conn)
            .await?;
        let profiles = server_probe_profiles::table
            .filter(server_probe_profiles::server_id.eq(server_id))
            .select((
                server_probe_profiles::name,
                server_probe_profiles::permission_level,
                server_probe_profiles::observed_at,
            ))
            .order(server_probe_profiles::name.asc())
            .load::<(String, Option<i32>, i64)>(conn)
            .await?;

        Ok(PlayerListResponse {
            players: players
                .into_iter()
                .map(|(player, level)| player_info(player, level))
                .collect(),
            probe_profiles: profiles
                .into_iter()
                .map(|(name, level, observed_at)| ProbeProfile {
                    name,
                    permission_level: level.map(|level| level as u32),
                    observed_at: timestamp(observed_at),
                })
                .collect(),
        })
    })
    .await
    .map_err(|e| db_err("list players", e))
}

pub async fn search(
    db: &DatabaseWrapper,
    body: PlayerSearchRequest,
) -> Result<PlayerSearchResponse, Status> {
    let status = body.status.map(db_status).transpose()?;
    if body.permission_level.is_some_and(|level| level > 4) {
        return Err(Status::invalid_argument(
            "permission level must be between 0 and 4",
        ));
    }
    let limit = page_limit(body.limit, DEFAULT_SEARCH_PAGE, MAX_SEARCH_PAGE);
    let mut conn = conn(db).await?;

    let pagination: Box<dyn BoxableExpression<_, Sqlite, SqlType = Bool>> = match body.offset_id {
        Some(id) => Box::new(players::id.lt(id)),
        None => Box::new(sql::<Bool>("TRUE")),
    };
    let needle = body
        .name_contains
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let name_filter: Box<dyn BoxableExpression<_, Sqlite, SqlType = Bool>> = match needle {
        Some(n) if n.contains('\0') => Box::new(sql::<Bool>("FALSE")),
        Some(n) => match trigram_query(n) {
            Some(pattern) => Box::new(
                sql::<Bool>(
                    "players.id IN (SELECT rowid FROM player_search WHERE player_search MATCH ",
                )
                .bind::<Text, _>(pattern)
                .sql(")"),
            ),
            None => Box::new(
                sql::<Bool>("instr(unicode_lower(players.name), unicode_lower(")
                    .bind::<Text, _>(n.to_string())
                    .sql(")) > 0"),
            ),
        },
        None => Box::new(sql::<Bool>("TRUE")),
    };
    let status_filter: Box<dyn BoxableExpression<_, Sqlite, SqlType = Bool>> = match status {
        Some(s) => Box::new(players::status.eq(s)),
        None => Box::new(sql::<Bool>("TRUE")),
    };
    let licensed_filter: Box<dyn BoxableExpression<_, Sqlite, SqlType = Bool>> = match body.licensed
    {
        Some(v) => Box::new(servers::is_online_mode.eq(v)),
        None => Box::new(sql::<Bool>("TRUE")),
    };

    let mut query = players::table
        .inner_join(servers::table)
        .left_join(
            server_probe_profiles::table.on(server_probe_profiles::server_id
                .eq(players::server_id)
                .and(server_probe_profiles::name.eq(players::name))),
        )
        .filter(pagination)
        .filter(name_filter)
        .filter(status_filter)
        .filter(licensed_filter)
        .order(players::id.desc())
        .select((
            PlayerModel::as_select(),
            ServerModelMini::as_select(),
            server_probe_profiles::permission_level.nullable(),
        ))
        .limit(limit)
        .into_boxed();
    if let Some(level) = body.permission_level {
        query = query.filter(server_probe_profiles::permission_level.eq(level as i32));
    }
    let results = query
        .load::<(PlayerModel, ServerModelMini, Option<i32>)>(&mut conn)
        .await
        .map_err(|e| db_err("search players", e))?;

    Ok(PlayerSearchResponse {
        players: results
            .into_iter()
            .map(|(player, server, permission_level)| PlayerSearchResult {
                id: player.id,
                server_id: player.server_id,
                server_ip: server.ip,
                server_port: server.port,
                name: player.name,
                status: proto_status(player.status),
                last_seen_at: timestamp(player.last_seen_at),
                licensed: server.is_online_mode,
                permission_level: permission_level.map(|level| level as u32),
            })
            .collect(),
    })
}

pub async fn update(db: &DatabaseWrapper, body: UpdatePlayerRequest) -> Result<(), Status> {
    let status = db_status(body.status)?;
    let mut conn = conn(db).await?;
    let affected = diesel::update(players::table)
        .filter(players::id.eq(body.id))
        .set(&PlayerUpdate { status: &status })
        .execute(&mut conn)
        .await
        .map_err(|e| db_err("update player", e))?;
    require_affected(affected, "player")
}

pub async fn delete(db: &DatabaseWrapper, id: i32) -> Result<(), Status> {
    let mut conn = conn(db).await?;
    let affected = diesel::delete(players::table.filter(players::id.eq(id)))
        .execute(&mut conn)
        .await
        .map_err(|e| db_err("delete player", e))?;
    require_affected(affected, "player")
}
