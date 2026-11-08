use std::{io, time::Duration};

use serde_json::Value;
use tokio::{net::TcpStream, time::timeout};

use crate::server_actions::{
    with_connection::{LOGIN_TIMEOUT, get_extra_data},
    without_connection::{PONG_TIMEOUT, STATUS_TIMEOUT, Status, get_status},
};

pub const PROBE_BUDGET: Duration = Duration::from_secs(
    STATUS_TIMEOUT.as_secs() + PONG_TIMEOUT.as_secs() + LOGIN_TIMEOUT.as_secs() + 1,
);

const MAX_VERSION_CHARS: usize = 256;
const MAX_PLAYER_NAME_CHARS: usize = 64;
const MAX_PLAYER_SAMPLE: usize = 128;
const FAVICON_PREFIX: &str = "data:image/png;base64,";

// EPERM, ENOMEM, EACCES, ENFILE, EMFILE, EADDRNOTAVAIL, ENETDOWN, ENETUNREACH, ENOBUFS
const LOCAL_ERRNOS: [i32; 9] = [1, 12, 13, 23, 24, 99, 100, 101, 105];

#[derive(Debug, Clone)]
pub struct ScanReport {
    pub ip: String,
    pub port: i32,
    pub version_name: String,
    pub protocol: i32,
    pub description: Value,
    pub players_online: i32,
    pub players_max: i32,
    pub player_names: Vec<String>,
    pub requires_mods: bool,
    pub favicon: Option<String>,
    pub ping: Option<i64>,
    pub extra: Option<ScanExtra>,
}

#[derive(Debug, Clone)]
pub struct ScanExtra {
    pub is_online_mode: bool,
    pub disconnect_reason: Option<Value>,
}

pub async fn probe(
    ip: &str,
    port: u16,
    tcp_stream: Option<TcpStream>,
    fetch_extra: bool,
    require_extra: bool,
) -> anyhow::Result<ScanReport> {
    let (status, ping) = get_status(ip, port, tcp_stream).await?;

    let extra = if fetch_extra {
        match get_extra_data(ip.to_string(), port, clamp_i32(status.version.protocol)).await {
            Ok(e) => Some(ScanExtra {
                is_online_mode: e.is_online_mode,
                disconnect_reason: e.disconnect_reason,
            }),
            Err(err) if require_extra => return Err(err),
            Err(_) => None,
        }
    } else {
        None
    };

    Ok(build_report(ip, port, status, ping, extra))
}

pub async fn check_server(ip: &str, port: u16) -> anyhow::Result<TcpStream> {
    let addr = format!("{}:{}", ip, port);
    Ok(timeout(Duration::from_millis(750), TcpStream::connect(&addr)).await??)
}

pub fn is_local_error(err: &anyhow::Error) -> bool {
    err.chain()
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .filter_map(io::Error::raw_os_error)
        .any(|code| LOCAL_ERRNOS.contains(&code))
}

fn build_report(
    ip: &str,
    port: u16,
    status: Status,
    ping: Option<i64>,
    extra: Option<ScanExtra>,
) -> ScanReport {
    let requires_mods = status.requires_mods();
    let mut description = status.description;
    strip_nul(&mut description);

    ScanReport {
        ip: ip.to_string(),
        port: port as i32,
        version_name: clean_text(&status.version.name, MAX_VERSION_CHARS),
        protocol: clamp_i32(status.version.protocol),
        description,
        players_online: clamp_count(status.players.online),
        players_max: clamp_count(status.players.max),
        player_names: status
            .players
            .sample
            .into_iter()
            .take(MAX_PLAYER_SAMPLE)
            .map(|p| clean_text(&p.name, MAX_PLAYER_NAME_CHARS))
            .filter(|name| !name.is_empty())
            .collect(),
        requires_mods,
        favicon: status.favicon.as_deref().and_then(normalize_favicon),
        ping,
        extra: extra.map(|mut e| {
            if let Some(reason) = &mut e.disconnect_reason {
                strip_nul(reason);
            }
            e
        }),
    }
}

fn clamp_i32(value: i64) -> i32 {
    value.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

fn clamp_count(value: i64) -> i32 {
    value.clamp(0, i32::MAX as i64) as i32
}

fn clean_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| *c != '\0')
        .take(max_chars)
        .collect()
}

// Postgres text and jsonb both reject NUL, which would fail the write on every replay.
fn strip_nul(value: &mut Value) {
    match value {
        Value::String(s) if s.contains('\0') => s.retain(|c| c != '\0'),
        Value::Array(items) => items.iter_mut().for_each(strip_nul),
        Value::Object(map) => {
            *map = std::mem::take(map)
                .into_iter()
                .map(|(key, mut item)| {
                    strip_nul(&mut item);
                    (key.replace('\0', ""), item)
                })
                .collect();
        }
        _ => {}
    }
}

fn normalize_favicon(raw: &str) -> Option<String> {
    let body = raw.strip_prefix(FAVICON_PREFIX)?;
    let body: String = body.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    let valid = !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    valid.then(|| format!("{FAVICON_PREFIX}{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(body: Value) -> Status {
        serde_json::from_value(body).expect("valid status")
    }

    fn report(body: Value) -> ScanReport {
        build_report("8.8.8.8", 25565, status(body), Some(5), None)
    }

    fn base() -> Value {
        json!({ "version": { "name": "1.20", "protocol": 765 }, "description": "hi" })
    }

    fn with(key: &str, value: Value) -> Value {
        let mut body = base();
        body[key] = value;
        body
    }

    #[test]
    fn player_counts_are_clamped_to_non_negative_i32() {
        let r = report(with(
            "players",
            json!({ "online": 99_999_999_999i64, "max": -5 }),
        ));
        assert_eq!(r.players_online, i32::MAX);
        assert_eq!(r.players_max, 0);
    }

    #[test]
    fn nul_bytes_are_removed_everywhere() {
        let mut body = base();
        body["version"]["name"] = json!("1.\u{0}20");
        body["description"] = json!({ "te\u{0}xt": "a\u{0}b", "extra": [{ "text": "\u{0}c" }] });
        body["players"] = json!({ "online": 1, "max": 2, "sample": [{ "name": "x\u{0}y" }] });
        let r = report(body);
        assert_eq!(r.version_name, "1.20");
        assert_eq!(
            r.description,
            json!({ "text": "ab", "extra": [{ "text": "c" }] })
        );
        assert_eq!(r.player_names, vec!["xy"]);
    }

    #[test]
    fn long_text_and_large_samples_are_capped() {
        let mut body = base();
        body["version"]["name"] = json!("v".repeat(5000));
        let sample: Vec<Value> = (0..5000)
            .map(|_| json!({ "name": "n".repeat(500) }))
            .collect();
        body["players"] = json!({ "online": 1, "max": 2, "sample": sample });
        let r = report(body);
        assert_eq!(r.version_name.chars().count(), MAX_VERSION_CHARS);
        assert_eq!(r.player_names.len(), MAX_PLAYER_SAMPLE);
        assert_eq!(r.player_names[0].chars().count(), MAX_PLAYER_NAME_CHARS);
    }

    #[test]
    fn favicon_must_be_base64_png_data_uri() {
        assert_eq!(
            report(with("favicon", json!("data:image/png;base64,QUJD+/==")))
                .favicon
                .as_deref(),
            Some("data:image/png;base64,QUJD+/==")
        );
        assert_eq!(
            report(with("favicon", json!("data:image/png;base64,QU\nJD")))
                .favicon
                .as_deref(),
            Some("data:image/png;base64,QUJD")
        );
        for bad in [
            "https://evil.example/x.png",
            "data:text/html;base64,QUJD",
            "data:image/png;base64,",
            "data:image/png;base64,<script>",
        ] {
            assert_eq!(report(with("favicon", json!(bad))).favicon, None, "{bad}");
        }
    }

    #[test]
    fn huge_protocol_saturates() {
        let mut body = base();
        body["version"]["protocol"] = json!(i64::MAX);
        assert_eq!(report(body).protocol, i32::MAX);
    }

    #[test]
    fn local_errors_are_recognised_through_context() {
        let local = anyhow::Error::from(io::Error::from_raw_os_error(24)).context("connect");
        assert!(is_local_error(&local));
        let remote = anyhow::Error::from(io::Error::from_raw_os_error(111));
        assert!(!is_local_error(&remote));
        assert!(!is_local_error(&anyhow::anyhow!("bad json")));
    }
}
