use std::collections::BTreeSet;

use proto::worker::{LoaderEvidence, ServerReport};
use serde_json::Value;

use crate::chat::ChatObject;

const MAX_IP_CHARS: usize = 255;
pub(crate) const MAX_VERSION_CHARS: usize = 256;
const MAX_MOTD_CHARS: usize = 4096;
pub(crate) const MAX_PLAYER_NAME_CHARS: usize = 64;
const MAX_PLAYER_NAMES: usize = 1024;
const MAX_FAVICON_BYTES: usize = 64 * 1024;
const MAX_CHAT_JSON_BYTES: usize = 128 * 1024;
const FAVICON_PREFIXES: [&str; 4] = [
    "data:image/png;base64,",
    "data:image/jpeg;base64,",
    "data:image/gif;base64,",
    "data:image/webp;base64,",
];

pub fn clean_text(input: &str, max_chars: usize) -> String {
    input
        .chars()
        .filter(|c| *c != '\0')
        .take(max_chars)
        .collect()
}

pub fn clean_json(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(s.replace('\0', "")),
        Value::Array(items) => Value::Array(items.into_iter().map(clean_json).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k.replace('\0', ""), clean_json(v)))
                .collect(),
        ),
        other => other,
    }
}

pub fn parse_chat_json(raw: &str) -> Value {
    if raw.len() > MAX_CHAT_JSON_BYTES {
        return Value::Null;
    }
    serde_json::from_str(raw).map_or(Value::Null, clean_json)
}

// See docs/adr/0009-store-and-render-untrusted-report-data.md
pub fn clean_favicon(favicon: Option<&str>) -> Option<&str> {
    favicon.filter(|f| {
        f.len() <= MAX_FAVICON_BYTES
            && !f.contains('\0')
            && FAVICON_PREFIXES.iter().any(|p| f.starts_with(p))
    })
}

pub fn clamp_player_count(count: i32) -> i16 {
    count.clamp(0, i16::MAX as i32) as i16
}

pub fn clean_player_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| n.chars().count() <= MAX_PLAYER_NAME_CHARS)
        .map(|n| n.replace('\0', ""))
        .filter(|n| !n.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(MAX_PLAYER_NAMES)
        .collect()
}

fn motd_from_description(description: &Value) -> String {
    let motd = serde_json::from_value::<ChatObject>(description.clone())
        .map(|chat| chat.get_motd())
        .unwrap_or_default();
    clean_text(&motd, MAX_MOTD_CHARS)
}

pub struct CleanReport<'a> {
    pub ip: String,
    pub version_name: String,
    pub description: Value,
    pub motd: String,
    pub favicon: Option<&'a str>,
    pub loader_evidence: Option<i32>,
    pub extra: Option<CleanExtra>,
    pub players_online: i16,
    pub players_max: i16,
    pub player_names: Vec<String>,
}

pub struct CleanExtra {
    pub is_online_mode: bool,
    pub disconnect_reason: Option<Value>,
}

impl<'a> From<&'a ServerReport> for CleanReport<'a> {
    fn from(report: &'a ServerReport) -> Self {
        let description = parse_chat_json(&report.description_json);
        let motd = motd_from_description(&description);
        CleanReport {
            ip: clean_ip(&report.ip),
            version_name: clean_text(&report.version_name, MAX_VERSION_CHARS),
            description,
            motd,
            favicon: clean_favicon(report.favicon.as_deref()),
            loader_evidence: report
                .loader_evidence
                .filter(|&value| LoaderEvidence::try_from(value).is_ok()),
            extra: report.extra.as_ref().map(|e| CleanExtra {
                is_online_mode: e.is_online_mode,
                disconnect_reason: e.disconnect_reason_json.as_deref().map(parse_chat_json),
            }),
            players_online: clamp_player_count(report.players_online),
            players_max: clamp_player_count(report.players_max),
            player_names: clean_player_names(&report.player_names),
        }
    }
}

pub fn clean_ip(ip: &str) -> String {
    clean_text(ip, MAX_IP_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::worker::ServerExtra;
    use serde_json::json;

    #[test]
    fn nul_bytes_are_removed_from_nested_json() {
        let cleaned = parse_chat_json(r#"{"te\u0000xt":"a\u0000b","extra":[{"text":"\u0000"}]}"#);
        assert_eq!(cleaned, json!({"text": "ab", "extra": [{"text": ""}]}));
    }

    #[test]
    fn oversized_and_invalid_chat_json_become_null() {
        assert_eq!(parse_chat_json("{not json"), Value::Null);
        let huge = format!("\"{}\"", "a".repeat(MAX_CHAT_JSON_BYTES + 1));
        assert_eq!(parse_chat_json(&huge), Value::Null);
    }

    #[test]
    fn text_is_truncated_on_char_boundaries() {
        assert_eq!(clean_text("éé\0é", 2), "éé");
    }

    #[test]
    fn player_counts_saturate_instead_of_wrapping() {
        assert_eq!(clamp_player_count(70_000), i16::MAX);
        assert_eq!(clamp_player_count(-4), 0);
        assert_eq!(clamp_player_count(12), 12);
    }

    #[test]
    fn favicon_must_be_a_small_inline_raster_image() {
        let ok = "data:image/png;base64,AAAA";
        assert_eq!(clean_favicon(Some(ok)), Some(ok));
        assert_eq!(clean_favicon(Some("https://evil.test/a.png")), None);
        assert_eq!(clean_favicon(Some("data:image/svg+xml;base64,AAAA")), None);
        let huge = format!("data:image/png;base64,{}", "A".repeat(MAX_FAVICON_BYTES));
        assert_eq!(clean_favicon(Some(&huge)), None);
    }

    #[test]
    fn player_names_are_deduped_bounded_and_ordered() {
        let long = "x".repeat(MAX_PLAYER_NAME_CHARS + 1);
        let names = vec![
            "bob".to_string(),
            "alice".to_string(),
            "bob".to_string(),
            "\0".to_string(),
            long,
        ];
        assert_eq!(clean_player_names(&names), vec!["alice", "bob"]);

        let many: Vec<String> = (0..MAX_PLAYER_NAMES + 5).map(|i| format!("p{i}")).collect();
        assert_eq!(clean_player_names(&many).len(), MAX_PLAYER_NAMES);
    }

    #[test]
    fn report_conversion_applies_every_rule() {
        let report = ServerReport {
            ip: "1.2.3.4".into(),
            version_name: "Paper\0 1.21".into(),
            description_json: r#"{"text":"§cHi\u0000"}"#.into(),
            players_online: 99_999,
            players_max: -1,
            favicon: Some("http://x".into()),
            extra: Some(ServerExtra {
                is_online_mode: true,
                disconnect_reason_json: Some("\"nope\\u0000\"".into()),
            }),
            ..Default::default()
        };
        let clean = CleanReport::from(&report);
        assert_eq!(clean.version_name, "Paper 1.21");
        assert_eq!(clean.motd, "Hi");
        assert_eq!(clean.players_online, i16::MAX);
        assert_eq!(clean.players_max, 0);
        assert_eq!(clean.favicon, None);
        assert_eq!(clean.extra.unwrap().disconnect_reason, Some(json!("nope")));
    }
}
