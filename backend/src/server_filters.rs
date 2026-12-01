//! Optional server-property filters shared by the dashboard server list query
//! (`ApiService::list_servers`) and the worker update-target query
//! (`persistence::fetch_update_targets_batch`). Keeping the predicate
//! construction in one place means the two paths can never drift on filter
//! semantics. Mirrors the `worker.ServerFilter` proto message and the dashboard
//! `ServerListRequest` filter fields.

use crate::models::servers::JoinStatus;

/// Optional filters over the `servers` table. `None` means "no constraint".
#[derive(Debug, Default, Clone)]
pub struct ServerFilters {
    pub online: Option<bool>,
    pub licensed: Option<bool>, // is_online_mode
    pub checked: Option<bool>,
    pub crashed: Option<bool>,
    pub requires_mods: Option<bool>,
    pub has_players: Option<bool>,
    pub has_none_players: Option<bool>,
    pub join_status: Option<JoinStatus>,
    pub query: Option<String>,
    pub min_players: Option<i32>,
    pub max_ping: Option<i64>,
    pub version: Option<String>,
}

impl From<&proto::worker::ServerFilter> for ServerFilters {
    fn from(f: &proto::worker::ServerFilter) -> Self {
        ServerFilters {
            online: f.online,
            licensed: f.licensed,
            checked: f.checked,
            crashed: f.crashed,
            requires_mods: f.requires_mods,
            has_players: f.has_players,
            has_none_players: f.has_none_players,
            join_status: f.join_status.as_deref().and_then(parse_join_status),
            query: f.query.clone(),
            ..Default::default()
        }
    }
}

/// Escapes LIKE/ILIKE wildcards (`%`, `_`) and the escape char (`\`) in a
/// user-supplied search needle so it is matched literally inside `%...%`.
pub fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub fn validate_join_status(raw: Option<&str>) -> Result<(), tonic::Status> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if parse_join_status(s).is_none() => Err(tonic::Status::invalid_argument(format!(
            "unknown join_status: {s}"
        ))),
        _ => Ok(()),
    }
}

/// Parses the DB enum text of a `join_status` (case-insensitive, matching either
/// the lowercase Postgres labels or the capitalized frontend variants) into the
/// diesel enum. Returns `None` for an unknown/empty value ("no constraint").
pub fn parse_join_status(s: &str) -> Option<JoinStatus> {
    match s.trim().to_ascii_lowercase().as_str() {
        "undetermined" => Some(JoinStatus::Undetermined),
        "spoofable" => Some(JoinStatus::Spoofable),
        "whitelist" => Some(JoinStatus::Whitelist),
        "password" => Some(JoinStatus::Password),
        "modded" => Some(JoinStatus::Modded),
        "broken" => Some(JoinStatus::Broken),
        _ => None,
    }
}

/// Applies every set filter in `$filters` (a `&ServerFilters`) to a Diesel query
/// whose FROM clause includes `servers`. Works for both a bare `servers::table`
/// and a join because each predicate is boxed and its query source is inferred
/// at the call site. Returns the query with the filters chained on.
#[macro_export]
macro_rules! apply_server_filters {
    ($query:expr, $filters:expr) => {{
        use ::diesel::PgTextExpressionMethods;
        use ::diesel::dsl::{exists, not, sql};
        use ::diesel::pg::Pg;
        use ::diesel::prelude::*;
        use ::diesel::sql_types::Bool;
        use $crate::models::players::PlayerStatus;
        use $crate::schema::{players, servers};

        let f = $filters;

        let online: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> = match f.online {
            Some(v) => Box::new(servers::is_online.eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let licensed: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> = match f.licensed
        {
            Some(v) => Box::new(servers::is_online_mode.eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let checked: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> = match f.checked {
            Some(v) => Box::new(servers::is_checked.assume_not_null().eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let crashed: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> = match f.crashed {
            Some(v) => Box::new(servers::is_crashed.assume_not_null().eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let requires_mods: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> =
            match f.requires_mods {
                Some(v) => Box::new(servers::requires_mods.eq(v)),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let has_players: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> =
            match f.has_players {
                Some(true) => Box::new(exists(
                    players::table.filter(players::server_id.eq(servers::id)),
                )),
                Some(false) => Box::new(not(exists(
                    players::table.filter(players::server_id.eq(servers::id)),
                ))),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let has_none_players: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> =
            match f.has_none_players {
                Some(true) => Box::new(exists(
                    players::table
                        .filter(players::server_id.eq(servers::id))
                        .filter(players::status.eq(PlayerStatus::None)),
                )),
                Some(false) => Box::new(not(exists(
                    players::table
                        .filter(players::server_id.eq(servers::id))
                        .filter(players::status.eq(PlayerStatus::None)),
                ))),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let join_status: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> =
            match f.join_status {
                Some(v) => Box::new(servers::join_status.eq(v)),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let search: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> =
            match f.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(n) => {
                    let pattern = format!("%{}%", $crate::server_filters::escape_like(n));
                    Box::new(
                        servers::ip
                            .ilike(pattern.clone())
                            .or(servers::version_name.ilike(pattern.clone()))
                            .or(servers::motd.ilike(pattern)),
                    )
                }
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let min_players: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> =
            match f.min_players {
                Some(v) if v > i32::from(i16::MAX) => Box::new(sql::<Bool>("FALSE")),
                Some(v) => {
                    Box::new(servers::players_online.ge($crate::sanitize::clamp_player_count(v)))
                }
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let max_ping: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> = match f.max_ping
        {
            Some(v) => Box::new(servers::ping.assume_not_null().le(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let version: Box<dyn ::diesel::BoxableExpression<_, Pg, SqlType = Bool>> = match f
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(v) => Box::new(
                servers::version_name
                    .ilike(format!("%{}%", $crate::server_filters::escape_like(v))),
            ),
            None => Box::new(sql::<Bool>("TRUE")),
        };

        $query
            .filter(online)
            .filter(licensed)
            .filter(checked)
            .filter(crashed)
            .filter(requires_mods)
            .filter(has_players)
            .filter(has_none_players)
            .filter(join_status)
            .filter(search)
            .filter(min_players)
            .filter(max_ping)
            .filter(version)
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_like_neutralises_wildcards() {
        assert_eq!(escape_like(r"100%_a\b"), r"100\%\_a\\b");
    }

    #[test]
    fn unknown_join_status_is_rejected_not_widened() {
        assert!(validate_join_status(Some("spoofable")).is_ok());
        assert!(validate_join_status(Some("Spoofable")).is_ok());
        assert!(validate_join_status(Some("  ")).is_ok());
        assert!(validate_join_status(None).is_ok());
        assert!(validate_join_status(Some("spofable")).is_err());
    }
}
