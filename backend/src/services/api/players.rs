use diesel::{PgTextExpressionMethods, dsl::sql, pg::Pg, prelude::*, sql_types::Bool};
use diesel_async::RunQueryDsl;
use proto::api::{
    Player, PlayerListResponse, PlayerSearchRequest, PlayerSearchResponse, PlayerSearchResult,
    UpdatePlayerRequest,
};
use tonic::Status;

use super::{
    conn,
    convert::{db_status, page_limit, proto_status},
    db_err, require_affected,
};
use crate::{
    database::DatabaseWrapper,
    models::{
        players::{PlayerModel, PlayerUpdate},
        servers::ServerModelMini,
    },
    schema::{players, servers},
    server_filters::escape_like,
};

const DEFAULT_SEARCH_PAGE: i64 = 50;
const MAX_SEARCH_PAGE: i64 = 500;
const MAX_SERVER_PLAYERS: i64 = 5000;

pub async fn list(db: &DatabaseWrapper, server_id: i32) -> Result<PlayerListResponse, Status> {
    let mut conn = conn(db).await?;
    let result = players::table
        .filter(players::server_id.eq(server_id))
        .select(PlayerModel::as_select())
        .order(players::last_seen_at.desc())
        .limit(MAX_SERVER_PLAYERS)
        .load::<PlayerModel>(&mut conn)
        .await
        .map_err(|e| db_err("list players", e))?;

    Ok(PlayerListResponse {
        players: result
            .into_iter()
            .map(|p| Player {
                id: p.id,
                server_id: p.server_id,
                name: p.name,
                status: proto_status(p.status),
                last_seen_at: p.last_seen_at.to_rfc3339(),
            })
            .collect(),
    })
}

fn name_pattern(needle: Option<&str>) -> Option<String> {
    needle
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like(s)))
}

pub async fn search(
    db: &DatabaseWrapper,
    body: PlayerSearchRequest,
) -> Result<PlayerSearchResponse, Status> {
    let status = body.status.map(db_status).transpose()?;
    let limit = page_limit(body.limit, DEFAULT_SEARCH_PAGE, MAX_SEARCH_PAGE);
    let mut conn = conn(db).await?;

    let pagination: Box<dyn BoxableExpression<_, Pg, SqlType = Bool>> = match body.offset_id {
        Some(id) => Box::new(players::id.lt(id)),
        None => Box::new(sql::<Bool>("TRUE")),
    };
    let name_filter: Box<dyn BoxableExpression<_, Pg, SqlType = Bool>> =
        match name_pattern(body.name_contains.as_deref()) {
            Some(pattern) => Box::new(players::name.ilike(pattern)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
    let status_filter: Box<dyn BoxableExpression<_, Pg, SqlType = Bool>> = match status {
        Some(s) => Box::new(players::status.eq(s)),
        None => Box::new(sql::<Bool>("TRUE")),
    };
    let licensed_filter: Box<dyn BoxableExpression<_, Pg, SqlType = Bool>> = match body.licensed {
        Some(v) => Box::new(servers::is_online_mode.eq(v)),
        None => Box::new(sql::<Bool>("TRUE")),
    };

    let results = players::table
        .inner_join(servers::table.on(servers::id.eq(players::server_id)))
        .filter(pagination)
        .filter(name_filter)
        .filter(status_filter)
        .filter(licensed_filter)
        .order(players::id.desc())
        .select((PlayerModel::as_select(), ServerModelMini::as_select()))
        .limit(limit)
        .load::<(PlayerModel, ServerModelMini)>(&mut conn)
        .await
        .map_err(|e| db_err("search players", e))?;

    Ok(PlayerSearchResponse {
        players: results
            .into_iter()
            .map(|(player, server)| PlayerSearchResult {
                id: player.id,
                server_id: player.server_id,
                server_ip: server.ip,
                name: player.name,
                status: proto_status(player.status),
                last_seen_at: player.last_seen_at.to_rfc3339(),
                licensed: server.is_online_mode,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_search_escapes_wildcards_and_ignores_blank() {
        assert_eq!(name_pattern(Some(" a_b% ")).unwrap(), r"%a\_b\%%");
        assert_eq!(name_pattern(Some("   ")), None);
        assert_eq!(name_pattern(None), None);
    }
}
