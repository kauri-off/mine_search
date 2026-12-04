use chrono::DateTime;
use proto::api::{
    JoinStatus as ProtoJoinStatus, Player, PlayerStatus as ProtoPlayerStatus, ServerInfo,
    ServerListRequest, ServerSort,
};
use tonic::Status;

use crate::{
    html::parse_html,
    models::{
        players::{PlayerModel, PlayerStatus as DbStatus},
        servers::{JoinStatus, ServerModel},
    },
    sanitize::clean_favicon,
    server_filters::ServerFilters,
};

const DEFAULT_PORT: i32 = 25565;

pub fn page_limit(requested: i64, default: i64, max: i64) -> i64 {
    if requested <= 0 {
        default
    } else {
        requested.min(max)
    }
}

pub fn proto_status(s: DbStatus) -> i32 {
    match s {
        DbStatus::None => ProtoPlayerStatus::None as i32,
        DbStatus::Regular => ProtoPlayerStatus::Regular as i32,
        DbStatus::Admin => ProtoPlayerStatus::Admin as i32,
    }
}

pub fn player_info(player: PlayerModel, permission_level: Option<i32>) -> Player {
    Player {
        id: player.id,
        server_id: player.server_id,
        name: player.name,
        status: proto_status(player.status),
        last_seen_at: timestamp(player.last_seen_at),
        permission_level: permission_level.map(|level| level as u32),
    }
}

pub fn db_status(i: i32) -> Result<DbStatus, Status> {
    match ProtoPlayerStatus::try_from(i) {
        Ok(ProtoPlayerStatus::None) => Ok(DbStatus::None),
        Ok(ProtoPlayerStatus::Regular) => Ok(DbStatus::Regular),
        Ok(ProtoPlayerStatus::Admin) => Ok(DbStatus::Admin),
        Err(_) => Err(Status::invalid_argument("unknown player status")),
    }
}

pub fn proto_join_status(s: JoinStatus) -> i32 {
    match s {
        JoinStatus::Undetermined => ProtoJoinStatus::Undetermined as i32,
        JoinStatus::Spoofable => ProtoJoinStatus::Spoofable as i32,
        JoinStatus::Whitelist => ProtoJoinStatus::Whitelist as i32,
        JoinStatus::Password => ProtoJoinStatus::Password as i32,
        JoinStatus::Modded => ProtoJoinStatus::Modded as i32,
        JoinStatus::Broken => ProtoJoinStatus::Broken as i32,
    }
}

pub fn db_join_status(i: i32) -> Result<JoinStatus, Status> {
    match ProtoJoinStatus::try_from(i) {
        Ok(ProtoJoinStatus::Undetermined) => Ok(JoinStatus::Undetermined),
        Ok(ProtoJoinStatus::Spoofable) => Ok(JoinStatus::Spoofable),
        Ok(ProtoJoinStatus::Whitelist) => Ok(JoinStatus::Whitelist),
        Ok(ProtoJoinStatus::Password) => Ok(JoinStatus::Password),
        Ok(ProtoJoinStatus::Modded) => Ok(JoinStatus::Modded),
        Ok(ProtoJoinStatus::Broken) => Ok(JoinStatus::Broken),
        Err(_) => Err(Status::invalid_argument("unknown join status")),
    }
}

pub fn timestamp(micros: i64) -> String {
    DateTime::from_timestamp_micros(micros)
        .unwrap_or_default()
        .to_rfc3339()
}

fn render_chat(value: &str) -> String {
    parse_html(serde_json::from_str(value).unwrap_or_default())
}

pub fn server_info((server, favicon): (ServerModel, Option<String>)) -> ServerInfo {
    let favicon = clean_favicon(favicon.as_deref()).map(str::to_string);
    ServerInfo {
        id: server.id,
        ip: server.ip,
        port: server.port,
        online: server.players_online,
        max: server.players_max,
        version_name: server.version_name,
        protocol: server.protocol,
        license: server.is_online_mode,
        disconnect_reason_html: server.disconnect_reason.as_deref().map(render_chat),
        updated: timestamp(server.updated_at),
        description_html: render_chat(&server.description),
        was_online: server.is_online,
        is_checked: server.is_checked,
        join_status: proto_join_status(server.join_status),
        is_crashed: server.is_crashed,
        requires_mods: server.requires_mods,
        loader_evidence: server.loader_evidence,
        address_revision: server.address_revision,
        advanced_ping_update: false,
        probe_permissions_update: false,
        favicon,
        ping: server.ping,
        created: timestamp(server.created_at),
    }
}

pub fn filters_from(body: &ServerListRequest) -> Result<ServerFilters, Status> {
    Ok(ServerFilters {
        online: body.online,
        licensed: body.licensed,
        checked: body.checked,
        crashed: body.crashed,
        requires_mods: body.requires_mods,
        has_players: body.has_players,
        has_none_players: body.has_none_players,
        join_status: body.join_status.map(db_join_status).transpose()?,
        query: body.query.clone(),
        min_players: body.min_players,
        max_ping: body.max_ping,
        version: body.version.clone(),
    })
}

pub fn parse_addr(addr: &str) -> Result<(String, i32), Status> {
    let addr = addr.trim();
    let invalid = || Status::invalid_argument(format!("Invalid address: {addr}"));
    let parse_port = |s: &str| -> Result<i32, Status> {
        s.parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .map(i32::from)
            .ok_or_else(|| Status::invalid_argument(format!("Invalid port: {s}")))
    };

    let (ip, port) = if let Some(rest) = addr.strip_prefix('[') {
        let (ip, after) = rest.split_once(']').ok_or_else(invalid)?;
        let port = match after.strip_prefix(':') {
            Some(p) => parse_port(p)?,
            None if after.is_empty() => DEFAULT_PORT,
            None => return Err(invalid()),
        };
        (ip, port)
    } else {
        match addr.split_once(':') {
            Some((ip, port)) if !port.contains(':') => (ip, parse_port(port)?),
            _ => (addr, DEFAULT_PORT),
        }
    };

    if ip.is_empty() {
        return Err(invalid());
    }
    Ok((ip.to_string(), port))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    Newest { id: i32 },
    Players { players: i32, id: i32 },
    Ping { ping: Option<i64>, id: i32 },
    Updated { micros: i64, id: i32 },
}

pub fn server_sort(raw: Option<i32>) -> Result<ServerSort, Status> {
    ServerSort::try_from(raw.unwrap_or_default())
        .map_err(|_| Status::invalid_argument("unknown sort"))
}

impl Cursor {
    pub fn after(sort: ServerSort, server: &ServerModel) -> Cursor {
        let id = server.id;
        match sort {
            ServerSort::Newest => Cursor::Newest { id },
            ServerSort::PlayersDesc => Cursor::Players {
                players: server.players_online,
                id,
            },
            ServerSort::PingAsc => Cursor::Ping {
                ping: server.ping,
                id,
            },
            ServerSort::RecentlyUpdated => Cursor::Updated {
                micros: server.updated_at,
                id,
            },
        }
    }

    pub fn encode(&self) -> String {
        match self {
            Cursor::Newest { id } => format!("n:{id}"),
            Cursor::Players { players, id } => format!("p:{players}:{id}"),
            Cursor::Ping { ping: Some(p), id } => format!("g:{p}:{id}"),
            Cursor::Ping { ping: None, id } => format!("g:none:{id}"),
            Cursor::Updated { micros, id } => format!("u:{micros}:{id}"),
        }
    }

    pub fn parse(raw: &str, sort: ServerSort) -> Result<Cursor, Status> {
        let invalid = || Status::invalid_argument("invalid cursor");
        let mut parts = raw.split(':');
        let tag = parts.next().ok_or_else(invalid)?;
        let (value, id) = match (parts.next(), parts.next(), parts.next()) {
            (Some(id), None, None) => (None, id),
            (Some(value), Some(id), None) => (Some(value), id),
            _ => return Err(invalid()),
        };
        let id: i32 = id.parse().map_err(|_| invalid())?;
        match (sort, tag, value) {
            (ServerSort::Newest, "n", None) => Ok(Cursor::Newest { id }),
            (ServerSort::PlayersDesc, "p", Some(v)) => Ok(Cursor::Players {
                players: v.parse().map_err(|_| invalid())?,
                id,
            }),
            (ServerSort::PingAsc, "g", Some("none")) => Ok(Cursor::Ping { ping: None, id }),
            (ServerSort::PingAsc, "g", Some(v)) => Ok(Cursor::Ping {
                ping: Some(v.parse().map_err(|_| invalid())?),
                id,
            }),
            (ServerSort::RecentlyUpdated, "u", Some(v)) => {
                let micros: i64 = v.parse().map_err(|_| invalid())?;
                DateTime::from_timestamp_micros(micros).ok_or_else(invalid)?;
                Ok(Cursor::Updated { micros, id })
            }
            _ => Err(invalid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::Code;

    #[test]
    fn limits_default_and_cap() {
        assert_eq!(page_limit(0, 50, 200), 50);
        assert_eq!(page_limit(-3, 50, 200), 50);
        assert_eq!(page_limit(20, 50, 200), 20);
        assert_eq!(page_limit(i64::MAX, 50, 200), 200);
    }

    #[test]
    fn unknown_enum_values_are_rejected() {
        assert_eq!(db_status(99).err().unwrap().code(), Code::InvalidArgument);
        assert_eq!(
            db_join_status(99).err().unwrap().code(),
            Code::InvalidArgument
        );
        assert_eq!(
            server_sort(Some(99)).unwrap_err().code(),
            Code::InvalidArgument
        );
        assert_eq!(server_sort(None).unwrap(), ServerSort::Newest);
    }

    #[test]
    fn addresses_parse_with_valid_ports_only() {
        assert_eq!(parse_addr("1.2.3.4").unwrap(), ("1.2.3.4".into(), 25565));
        assert_eq!(parse_addr(" 1.2.3.4:7 ").unwrap(), ("1.2.3.4".into(), 7));
        assert_eq!(parse_addr("[::1]:9").unwrap(), ("::1".into(), 9));
        assert_eq!(parse_addr("[::1]").unwrap(), ("::1".into(), 25565));
        assert_eq!(parse_addr("::1").unwrap(), ("::1".into(), 25565));
        for bad in [
            "1.2.3.4:0",
            "1.2.3.4:70000",
            "1.2.3.4:-1",
            ":25565",
            "",
            "[::1",
            "[::1]x",
        ] {
            assert!(parse_addr(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn cursors_round_trip() {
        let cases = [
            (ServerSort::Newest, Cursor::Newest { id: 5 }),
            (
                ServerSort::PlayersDesc,
                Cursor::Players { players: 12, id: 5 },
            ),
            (
                ServerSort::PingAsc,
                Cursor::Ping {
                    ping: Some(30),
                    id: 5,
                },
            ),
            (ServerSort::PingAsc, Cursor::Ping { ping: None, id: 5 }),
            (
                ServerSort::RecentlyUpdated,
                Cursor::Updated {
                    micros: 1_700_000_000_000_000,
                    id: 5,
                },
            ),
        ];
        for (sort, cursor) in cases {
            assert_eq!(Cursor::parse(&cursor.encode(), sort).unwrap(), cursor);
        }
    }

    #[test]
    fn cursors_reject_garbage_and_the_wrong_sort() {
        for raw in [
            "",
            "n",
            "n:x",
            "p:1",
            "p:1:2:3",
            "z:1:2",
            "u:99999999999999999999:1",
        ] {
            assert!(
                Cursor::parse(raw, ServerSort::PlayersDesc).is_err(),
                "{raw}"
            );
        }
        assert!(Cursor::parse("p:1:2", ServerSort::Newest).is_err());
    }
}
