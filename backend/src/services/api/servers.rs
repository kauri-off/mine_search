use std::sync::Arc;

use chrono::{DateTime, Utc};
use diesel::{
    PgSortExpressionMethods,
    pg::Pg,
    prelude::*,
    sql_types::{BigInt, Bool, Double, Integer, Nullable, Timestamptz},
};
use diesel_async::RunQueryDsl;
use futures::{Stream, stream};
use proto::api::{
    OverwriteServerRequest, ServerInfo, ServerListRequest, ServerListResponse, ServerSnapshot,
    ServerSnapshotsRequest, ServerSnapshotsResponse, ServerSort, ServerSummary,
    UpdateServerRequest,
};
use tokio::sync::broadcast::error::RecvError;
use tokio_stream::StreamExt;
use tonic::Status;

use super::{
    conn,
    convert::{Cursor, db_join_status, filters_from, page_limit, server_info, server_sort},
    db_err, require_affected,
};
use crate::{
    database::DatabaseWrapper,
    models::{
        player_count_snapshots::SnapshotModel,
        servers::{JoinStatus, ServerModel},
    },
    sanitize::clean_text,
    schema::{self, servers},
    state::AppState,
};

const DEFAULT_PAGE: i64 = 50;
const MAX_PAGE: i64 = 200;
const MAX_SNAPSHOTS: i64 = 1000;
const MAX_VERSION_CHARS: usize = 256;

type ServerPredicate = Box<dyn BoxableExpression<servers::table, Pg, SqlType = Bool>>;

fn keyset(cursor: Cursor) -> ServerPredicate {
    let ping = || servers::ping.assume_not_null();
    match cursor {
        Cursor::Newest { id } => Box::new(servers::id.lt(id)),
        Cursor::Players { players, id } => Box::new(
            servers::players_online
                .lt(players)
                .or(servers::players_online.eq(players).and(servers::id.lt(id))),
        ),
        Cursor::Ping { ping: Some(p), id } => Box::new(
            ping()
                .gt(p)
                .or(ping().eq(p).and(servers::id.lt(id)))
                .or(servers::ping.is_null()),
        ),
        Cursor::Ping { ping: None, id } => {
            Box::new(servers::ping.is_null().and(servers::id.lt(id)))
        }
        Cursor::Updated { micros, id } => {
            let at = DateTime::from_timestamp_micros(micros).unwrap_or_default();
            Box::new(
                servers::updated_at
                    .lt(at)
                    .or(servers::updated_at.eq(at).and(servers::id.lt(id))),
            )
        }
    }
}

fn request_cursor(body: &ServerListRequest, sort: ServerSort) -> Result<Option<Cursor>, Status> {
    if let Some(raw) = body.cursor.as_deref().filter(|c| !c.is_empty()) {
        return Cursor::parse(raw, sort).map(Some);
    }
    match (body.offset_id, sort) {
        (None, _) => Ok(None),
        (Some(id), ServerSort::Newest) => Ok(Some(Cursor::Newest { id })),
        (Some(_), _) => Err(Status::invalid_argument(
            "offset_id requires the default sort",
        )),
    }
}

pub async fn list(
    db: &DatabaseWrapper,
    body: ServerListRequest,
) -> Result<ServerListResponse, Status> {
    let sort = server_sort(body.sort)?;
    let cursor = request_cursor(&body, sort)?;
    let filters = filters_from(&body)?;
    let limit = page_limit(body.limit, DEFAULT_PAGE, MAX_PAGE);
    let mut conn = conn(db).await?;

    let mut query = crate::apply_server_filters!(servers::table, &filters)
        .select(ServerModel::as_select())
        .limit(limit)
        .into_boxed();
    if let Some(cursor) = cursor {
        query = query.filter(keyset(cursor));
    }
    query = match sort {
        ServerSort::Newest => query.order(servers::id.desc()),
        ServerSort::PlayersDesc => {
            query.order((servers::players_online.desc(), servers::id.desc()))
        }
        ServerSort::PingAsc => query.order((servers::ping.asc().nulls_last(), servers::id.desc())),
        ServerSort::RecentlyUpdated => {
            query.order((servers::updated_at.desc(), servers::id.desc()))
        }
    };

    let rows = query
        .load::<ServerModel>(&mut conn)
        .await
        .map_err(|e| db_err("list servers", e))?;

    let next_cursor = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|s| Cursor::after(sort, s).encode()))
        .flatten();
    Ok(ServerListResponse {
        servers: rows.into_iter().map(server_info).collect(),
        next_cursor,
    })
}

pub async fn load_info(db: &DatabaseWrapper, ip: &str) -> Result<ServerInfo, Status> {
    load_info_for_row(db, ip, None).await
}

async fn load_info_for_row(
    db: &DatabaseWrapper,
    ip: &str,
    server_id: Option<i32>,
) -> Result<ServerInfo, Status> {
    let mut conn = conn(db).await?;
    let server = servers::table
        .filter(servers::ip.eq(ip))
        .select(ServerModel::as_select())
        .first::<ServerModel>(&mut conn)
        .await
        .optional()
        .map_err(|e| db_err("load server", e))?
        .filter(|server| server_id.is_none_or(|id| id == server.id))
        .ok_or_else(|| Status::not_found(format!("server '{ip}' not found")))?;
    Ok(server_info(server))
}

pub async fn stream_info(
    state: Arc<AppState>,
    ip: String,
) -> Result<impl Stream<Item = Result<ServerInfo, Status>> + Send + 'static, Status> {
    let rx = state.events.subscribe();
    let initial = load_info(&state.db, &ip).await?;
    let server_id = initial.id;

    let updates = stream::try_unfold(
        (rx, state.db.clone(), ip),
        move |(mut rx, db, ip)| async move {
            loop {
                match rx.recv().await {
                    Ok(id) if id != server_id => continue,
                    Ok(_) | Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => return Ok(None),
                }
            }
            let info = load_info_for_row(&db, &ip, Some(server_id)).await?;
            Ok(Some((info, (rx, db, ip))))
        },
    );

    Ok(tokio_stream::once(Ok(initial)).chain(updates))
}

pub async fn snapshots(
    db: &DatabaseWrapper,
    body: ServerSnapshotsRequest,
) -> Result<ServerSnapshotsResponse, Status> {
    let limit = page_limit(body.limit, MAX_SNAPSHOTS, MAX_SNAPSHOTS);
    let mut conn = conn(db).await?;
    let results: Vec<SnapshotModel> = schema::player_count_snapshots::table
        .filter(schema::player_count_snapshots::server_id.eq(body.server_id))
        .order(schema::player_count_snapshots::recorded_at.desc())
        .limit(limit)
        .load(&mut conn)
        .await
        .map_err(|e| db_err("load snapshots", e))?;

    Ok(ServerSnapshotsResponse {
        snapshots: results
            .into_iter()
            .map(|s| ServerSnapshot {
                server_id: s.server_id,
                players_online: i32::from(s.players_online),
                players_max: i32::from(s.players_max),
                recorded_at: s.recorded_at.to_rfc3339(),
            })
            .collect(),
    })
}

#[derive(QueryableByName)]
struct SnapshotAgg {
    #[diesel(sql_type = Integer)]
    peak: i32,
    #[diesel(sql_type = Double)]
    avg: f64,
    #[diesel(sql_type = BigInt)]
    samples: i64,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    first_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    last_at: Option<DateTime<Utc>>,
}

#[derive(QueryableByName)]
struct PlayerAgg {
    #[diesel(sql_type = BigInt)]
    known: i64,
    #[diesel(sql_type = BigInt)]
    admin: i64,
}

pub async fn summary(db: &DatabaseWrapper, server_id: i32) -> Result<ServerSummary, Status> {
    let mut conn = conn(db).await?;
    let created_at = servers::table
        .filter(servers::id.eq(server_id))
        .select(servers::created_at)
        .first::<DateTime<Utc>>(&mut conn)
        .await
        .optional()
        .map_err(|e| db_err("load server", e))?
        .ok_or_else(|| Status::not_found("server not found"))?;

    let snaps: SnapshotAgg = diesel::sql_query(
        "SELECT COALESCE(MAX(players_online), 0)::int4 AS peak, \
                COALESCE(AVG(players_online), 0)::float8 AS avg, \
                count(*) AS samples, \
                MIN(recorded_at) AS first_at, \
                MAX(recorded_at) AS last_at \
         FROM player_count_snapshots WHERE server_id = $1",
    )
    .bind::<Integer, _>(server_id)
    .get_result(&mut conn)
    .await
    .map_err(|e| db_err("snapshot summary", e))?;

    let players: PlayerAgg = diesel::sql_query(
        "SELECT count(*) AS known, count(*) FILTER (WHERE status = 'admin') AS admin \
         FROM players WHERE server_id = $1",
    )
    .bind::<Integer, _>(server_id)
    .get_result(&mut conn)
    .await
    .map_err(|e| db_err("player summary", e))?;

    Ok(ServerSummary {
        server_id,
        first_seen: created_at.to_rfc3339(),
        peak_online: snaps.peak,
        avg_online: snaps.avg,
        samples: snaps.samples,
        first_sample_at: snaps.first_at.map(|t| t.to_rfc3339()),
        last_sample_at: snaps.last_at.map(|t| t.to_rfc3339()),
        known_players: players.known,
        admin_players: players.admin,
    })
}

#[derive(AsChangeset)]
#[diesel(table_name = servers)]
struct ServerFlags {
    is_checked: Option<bool>,
    join_status: Option<JoinStatus>,
    is_crashed: Option<bool>,
}

pub async fn update(state: &AppState, body: UpdateServerRequest) -> Result<(), Status> {
    if body.is_checked.is_none() && body.join_status.is_none() && body.is_crashed.is_none() {
        return Err(Status::invalid_argument("no fields to update"));
    }
    let flags = ServerFlags {
        is_checked: body.is_checked,
        join_status: body.join_status.map(db_join_status).transpose()?,
        is_crashed: body.is_crashed,
    };
    let mut conn = conn(&state.db).await?;
    let id = diesel::update(servers::table)
        .filter(servers::ip.eq(&body.server_ip))
        .set(flags)
        .returning(servers::id)
        .get_result::<i32>(&mut conn)
        .await
        .optional()
        .map_err(|e| db_err("update server", e))?
        .ok_or_else(|| Status::not_found("server not found"))?;
    state.events.notify(id);
    Ok(())
}

#[derive(AsChangeset)]
#[diesel(table_name = servers)]
struct Overwrite {
    port: Option<i32>,
    version_name: Option<String>,
    protocol: Option<i32>,
    is_online_mode: Option<bool>,
    requires_mods: Option<bool>,
    is_online: Option<bool>,
    ping: Option<i64>,
    favicon: Option<String>,
    is_checked: Option<bool>,
    join_status: Option<JoinStatus>,
    is_crashed: Option<bool>,
}

fn overwrite_changes(body: OverwriteServerRequest) -> Result<Overwrite, Status> {
    if body.port.is_some_and(|p| !(1..=65535).contains(&p)) {
        return Err(Status::invalid_argument("port out of range"));
    }
    let empty = body.port.is_none()
        && body.version_name.is_none()
        && body.protocol.is_none()
        && body.is_online_mode.is_none()
        && body.requires_mods.is_none()
        && body.is_online.is_none()
        && body.ping.is_none()
        && body.favicon.is_none()
        && body.is_checked.is_none()
        && body.join_status.is_none()
        && body.is_crashed.is_none();
    if empty {
        return Err(Status::invalid_argument("no fields to update"));
    }
    Ok(Overwrite {
        port: body.port,
        version_name: body.version_name.map(|v| clean_text(&v, MAX_VERSION_CHARS)),
        protocol: body.protocol,
        is_online_mode: body.is_online_mode,
        requires_mods: body.requires_mods,
        is_online: body.is_online,
        ping: body.ping,
        favicon: body.favicon.map(|f| f.replace('\0', "")),
        is_checked: body.is_checked,
        join_status: body.join_status.map(db_join_status).transpose()?,
        is_crashed: body.is_crashed,
    })
}

pub async fn overwrite(state: &AppState, body: OverwriteServerRequest) -> Result<(), Status> {
    let id = body.server_id;
    let changes = overwrite_changes(body)?;
    let mut conn = conn(&state.db).await?;
    let affected = diesel::update(servers::table)
        .filter(servers::id.eq(id))
        .set(changes)
        .execute(&mut conn)
        .await
        .map_err(|e| db_err("overwrite server", e))?;
    require_affected(affected, "server")?;
    state.events.notify(id);
    Ok(())
}

pub async fn delete(state: &AppState, id: i32) -> Result<(), Status> {
    let mut conn = conn(&state.db).await?;
    let affected = diesel::delete(servers::table.filter(servers::id.eq(id)))
        .execute(&mut conn)
        .await
        .map_err(|e| db_err("delete server", e))?;
    require_affected(affected, "server")?;
    state.events.notify(id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::Code;

    #[test]
    fn overwrite_rejects_bad_port_and_empty_change() {
        let empty = OverwriteServerRequest {
            server_id: 1,
            ..Default::default()
        };
        assert_eq!(
            overwrite_changes(empty).err().unwrap().code(),
            Code::InvalidArgument
        );
        let bad = OverwriteServerRequest {
            server_id: 1,
            port: Some(70_000),
            ..Default::default()
        };
        assert_eq!(
            overwrite_changes(bad).err().unwrap().code(),
            Code::InvalidArgument
        );
        let ok = OverwriteServerRequest {
            server_id: 1,
            port: Some(25565),
            ..Default::default()
        };
        assert!(overwrite_changes(ok).is_ok());
    }

    #[test]
    fn offset_id_only_pages_the_default_sort() {
        let body = ServerListRequest {
            offset_id: Some(9),
            ..Default::default()
        };
        assert_eq!(
            request_cursor(&body, ServerSort::Newest).unwrap(),
            Some(Cursor::Newest { id: 9 })
        );
        assert!(request_cursor(&body, ServerSort::PlayersDesc).is_err());
    }
}
