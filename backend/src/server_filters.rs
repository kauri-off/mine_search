use crate::models::servers::JoinStatus;

#[derive(Debug, Default, Clone)]
pub struct ServerFilters {
    pub online: Option<bool>,
    pub licensed: Option<bool>,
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

pub fn trigram_query(needle: &str) -> Option<String> {
    (needle.chars().count() >= 3).then(|| format!("\"{}\"", needle.replace('"', "\"\"")))
}

pub fn validate_join_status(raw: Option<&str>) -> Result<(), tonic::Status> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if parse_join_status(s).is_none() => Err(tonic::Status::invalid_argument(format!(
            "unknown join_status: {s}"
        ))),
        _ => Ok(()),
    }
}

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

// See docs/adr/0003-catalog-api-contract.md#filtering-sorting-and-export
#[macro_export]
macro_rules! apply_server_filters {
    ($query:expr, $filters:expr) => {{
        use ::diesel::dsl::{exists, not, sql};
        use ::diesel::sqlite::Sqlite;
        use ::diesel::prelude::*;
        use ::diesel::sql_types::{Bool, Text};
        use $crate::models::players::PlayerStatus;
        use $crate::schema::{players, servers};

        let f = $filters;

        let online: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> = match f.online {
            Some(v) => Box::new(servers::is_online.eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let licensed: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> = match f.licensed
        {
            Some(v) => Box::new(servers::is_online_mode.eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let checked: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> = match f.checked {
            Some(v) => Box::new(servers::is_checked.assume_not_null().eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let crashed: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> = match f.crashed {
            Some(v) => Box::new(servers::is_crashed.assume_not_null().eq(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let requires_mods: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> =
            match f.requires_mods {
                Some(v) => Box::new(servers::requires_mods.eq(v)),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let has_players: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> =
            match f.has_players {
                Some(true) => Box::new(exists(
                    players::table.filter(players::server_id.eq(servers::id)),
                )),
                Some(false) => Box::new(not(exists(
                    players::table.filter(players::server_id.eq(servers::id)),
                ))),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let has_none_players: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> =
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
        let join_status: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> =
            match f.join_status {
                Some(v) => Box::new(servers::join_status.eq(v)),
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let search: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> =
            match f.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(n) if n.contains('\0') => Box::new(sql::<Bool>("FALSE")),
                Some(n) => match $crate::server_filters::trigram_query(n) {
                    Some(pattern) => Box::new(
                        sql::<Bool>("servers.id IN (SELECT rowid FROM server_search WHERE server_search MATCH ")
                            .bind::<Text, _>(pattern)
                            .sql(")"),
                    ),
                    None => {
                        let n = n.to_string();
                        Box::new(
                            sql::<Bool>("(instr(unicode_lower(servers.ip), unicode_lower(")
                                .bind::<Text, _>(n.clone())
                                .sql(")) > 0 OR instr(unicode_lower(servers.version_name), unicode_lower(")
                                .bind::<Text, _>(n.clone())
                                .sql(")) > 0 OR instr(unicode_lower(servers.motd), unicode_lower(")
                                .bind::<Text, _>(n)
                                .sql(")) > 0)"),
                        )
                    }
                },
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let min_players: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> =
            match f.min_players {
                Some(v) if v > i32::from(i16::MAX) => Box::new(sql::<Bool>("FALSE")),
                Some(v) => {
                    Box::new(servers::players_online.ge(i32::from($crate::sanitize::clamp_player_count(v))))
                }
                None => Box::new(sql::<Bool>("TRUE")),
            };
        let max_ping: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> = match f.max_ping
        {
            Some(v) => Box::new(servers::ping.assume_not_null().le(v)),
            None => Box::new(sql::<Bool>("TRUE")),
        };
        let version: Box<dyn ::diesel::BoxableExpression<_, Sqlite, SqlType = Bool>> = match f
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(v) if v.contains('\0') => Box::new(sql::<Bool>("FALSE")),
            Some(v) => match $crate::server_filters::trigram_query(v) {
                Some(pattern) => Box::new(
                    sql::<Bool>("servers.id IN (SELECT rowid FROM server_search WHERE version_name MATCH ")
                        .bind::<Text, _>(pattern)
                        .sql(")"),
                ),
                None => Box::new(
                    sql::<Bool>("instr(unicode_lower(servers.version_name), unicode_lower(")
                        .bind::<Text, _>(v.to_string())
                        .sql(")) > 0"),
                ),
            },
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
    fn trigram_query_quotes_literal() {
        assert_eq!(trigram_query(r#"a"%_"#).as_deref(), Some(r#""a""%_""#));
        assert_eq!(trigram_query("ёж"), None);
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
