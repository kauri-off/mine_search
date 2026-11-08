use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail};
use mc_protocol::prelude::*;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};

use crate::packets::*;

pub const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
pub const PONG_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Deserialize, Debug)]
pub struct Status {
    #[serde(default, deserialize_with = "lenient")]
    pub players: Players,
    pub version: Version,
    #[serde(default)]
    pub description: Value,
    #[serde(rename = "forgeData")]
    pub forge_data: Option<Value>,
    pub modinfo: Option<Value>,
    #[serde(default, deserialize_with = "lenient")]
    pub favicon: Option<String>,
}

/// Loader tokens in `version.name` implying a client needs a loader/mods to join.
/// "forge" also matches "neoforge"; hybrids (mohist/arclight/magma/catserver/banner)
/// carry their own name and are intentionally absent — they admit vanilla clients.
const LOADER_KEYWORDS: [&str; 5] = ["forge", "neoforge", "fabric", "quilt", "fml"];

impl Status {
    /// True when a vanilla client cannot join without downloading mods.
    /// `(heuristic || markers) && !server_side_only` — a loader named in the version
    /// string OR an advertised Forge/FML mod list flags the server, unless the Forge
    /// channels prove the mods are all optional (server-side-only), which cancels it.
    pub fn requires_mods(&self) -> bool {
        let name = self.version.name.to_ascii_lowercase();
        let heuristic = LOADER_KEYWORDS.iter().any(|kw| name.contains(kw));

        let markers = self.forge_data.is_some() || self.has_legacy_mods();

        (heuristic || markers) && !self.is_server_side_only()
    }

    /// True when legacy `modinfo` advertises at least one mod. An empty `modList`
    /// (commonly spoofed as `{ "type": "FML", "modList": [] }` to look
    /// Forge-friendly) requires nothing of the client, so a vanilla player can
    /// still join — that must not flag the server.
    fn has_legacy_mods(&self) -> bool {
        self.modinfo
            .as_ref()
            .and_then(|m| m.get("modList"))
            .and_then(Value::as_array)
            .is_some_and(|list| !list.is_empty())
    }

    /// True only when `forgeData` lists channels and *every* one is `required: false`.
    /// Truncated FML3 pings (channels live in the binary `"d"` blob → array empty/absent)
    /// and legacy `modinfo` (no channel data) fall through to `false`.
    fn is_server_side_only(&self) -> bool {
        let Some(channels) = self
            .forge_data
            .as_ref()
            .and_then(|f| f.get("channels"))
            .and_then(Value::as_array)
        else {
            return false;
        };
        !channels.is_empty()
            && channels
                .iter()
                .all(|c| c.get("required").and_then(Value::as_bool) == Some(false))
    }
}

#[derive(Deserialize, Debug, Default, Clone)]
pub struct Players {
    #[serde(default, deserialize_with = "lenient_int")]
    pub online: i64,
    #[serde(default, deserialize_with = "lenient_int")]
    pub max: i64,
    #[serde(default, deserialize_with = "lenient_sample")]
    pub sample: Vec<Player>,
}

#[derive(Debug, Clone)]
pub struct Player {
    pub name: String,
}

#[derive(Deserialize, Debug)]
pub struct Version {
    pub name: String,
    pub protocol: i64,
}

fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
}

fn lenient_int<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value
        .as_i64()
        .or_else(|| value.as_f64().map(|f| f as i64))
        .unwrap_or(0))
}

fn lenient_sample<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Player>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name")?.as_str())
                .map(|name| Player {
                    name: name.to_string(),
                })
                .collect()
        })
        .unwrap_or_default())
}

pub async fn get_status(
    ip: &str,
    port: u16,
    tcp_stream: Option<TcpStream>,
) -> anyhow::Result<(Status, Option<i64>)> {
    let connected = timeout(STATUS_TIMEOUT, async {
        match tcp_stream {
            Some(stream) => Ok(stream),
            None => TcpStream::connect(&format!("{}:{}", ip, port)).await,
        }
    })
    .await
    .map_err(|_| anyhow!("connect timed out"))??;
    status_exchange(connected, ip, port, STATUS_TIMEOUT, PONG_TIMEOUT).await
}

async fn status_exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    ip: &str,
    port: u16,
    status_timeout: Duration,
    pong_timeout: Duration,
) -> anyhow::Result<(Status, Option<i64>)> {
    let status = timeout(status_timeout, read_status(&mut stream, ip, port))
        .await
        .map_err(|_| anyhow!("status request timed out"))??;
    let ping = timeout(pong_timeout, measure_ping(&mut stream))
        .await
        .ok()
        .flatten();
    Ok((status, ping))
}

async fn read_status<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    ip: &str,
    port: u16,
) -> anyhow::Result<Status> {
    let handshake = c2s::Handshake {
        protocol_version: VarInt(765),
        server_address: ip.to_string(),
        server_port: port,
        intent: VarInt(1),
    };
    UncompressedPacket::from_packet(&handshake)?
        .write_async(stream)
        .await?;
    UncompressedPacket::from_packet(&c2s::StatusRequest {})?
        .write_async(stream)
        .await?;

    let packet = decode_frame(&read_frame(stream).await?, None)?;
    if packet.packet_id != s2c::StatusResponse::PACKET_ID {
        bail!("unexpected status packet 0x{:02x}", packet.packet_id);
    }
    let response: s2c::StatusResponse = packet.deserialize_payload()?;
    Ok(serde_json::from_str(&response.response)?)
}

async fn measure_ping<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> Option<i64> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let started = Instant::now();
    UncompressedPacket::from_packet(&c2s::PingRequest { timestamp })
        .ok()?
        .write_async(stream)
        .await
        .ok()?;
    let packet = decode_frame(&read_frame(stream).await.ok()?, None).ok()?;
    (packet.packet_id == s2c::PongResponse::PACKET_ID).then(|| started.elapsed().as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncWriteExt, DuplexStream, duplex};

    const SHORT: Duration = Duration::from_millis(100);

    async fn respond(server: &mut DuplexStream, id: i32, body: &str) {
        let mut payload = Vec::new();
        body.to_string().serialize(&mut payload).unwrap();
        UncompressedPacket::new(id, payload)
            .write_async(server)
            .await
            .unwrap();
    }

    const OK_BODY: &str = r#"{"version":{"name":"1.20","protocol":765},"description":"hi"}"#;

    async fn exchange(client: DuplexStream) -> anyhow::Result<(Status, Option<i64>)> {
        status_exchange(client, "8.8.8.8", 25565, SHORT, SHORT).await
    }

    #[tokio::test]
    async fn status_and_pong_are_read() {
        let (client, mut server) = duplex(1 << 20);
        respond(&mut server, 0x00, OK_BODY).await;
        UncompressedPacket::new(0x01, 7i64.to_be_bytes().to_vec())
            .write_async(&mut server)
            .await
            .unwrap();
        let (status, ping) = exchange(client).await.unwrap();
        assert_eq!(status.version.protocol, 765);
        assert!(ping.is_some());
    }

    #[tokio::test]
    async fn silent_pong_keeps_the_status() {
        let (client, mut server) = duplex(1 << 20);
        respond(&mut server, 0x00, OK_BODY).await;
        let (status, ping) = exchange(client).await.unwrap();
        assert_eq!(status.version.name, "1.20");
        assert_eq!(ping, None);
    }

    #[tokio::test]
    async fn wrong_pong_packet_reports_no_ping() {
        let (client, mut server) = duplex(1 << 20);
        respond(&mut server, 0x00, OK_BODY).await;
        respond(&mut server, 0x00, "junk").await;
        assert_eq!(exchange(client).await.unwrap().1, None);
    }

    #[tokio::test]
    async fn stalled_status_times_out() {
        let (client, _server) = duplex(1 << 20);
        let err = exchange(client).await.unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }

    #[tokio::test]
    async fn wrong_packet_id_is_rejected() {
        let (client, mut server) = duplex(1 << 20);
        respond(&mut server, 0x05, OK_BODY).await;
        assert!(exchange(client).await.is_err());
    }

    #[tokio::test]
    async fn malformed_json_is_rejected() {
        let (client, mut server) = duplex(1 << 20);
        respond(&mut server, 0x00, "{not json").await;
        assert!(exchange(client).await.is_err());
    }

    #[tokio::test]
    async fn deeply_nested_json_is_rejected_without_overflowing() {
        let (client, mut server) = duplex(1 << 20);
        respond(&mut server, 0x00, &"[".repeat(30_000)).await;
        assert!(exchange(client).await.is_err());
    }

    async fn write_length(server: &mut DuplexStream, len: i32) {
        let mut prefix = Vec::new();
        VarInt(len).write_sync(&mut prefix).unwrap();
        server.write_all(&prefix).await.unwrap();
    }

    #[tokio::test]
    async fn oversized_frame_is_rejected_before_reading_it() {
        let (client, mut server) = duplex(1 << 20);
        write_length(&mut server, MAX_FRAME_LEN as i32 + 1).await;
        let err = exchange(client).await.unwrap_err();
        assert!(format!("{err:#}").contains("invalid frame length"));
    }

    #[tokio::test]
    async fn negative_frame_length_is_rejected() {
        let (client, mut server) = duplex(1 << 20);
        write_length(&mut server, -1).await;
        assert!(exchange(client).await.is_err());
    }

    #[tokio::test]
    async fn empty_frame_is_rejected() {
        let (client, mut server) = duplex(1 << 20);
        write_length(&mut server, 0).await;
        assert!(exchange(client).await.is_err());
    }

    #[tokio::test]
    async fn overlong_varint_is_rejected() {
        let (client, mut server) = duplex(1 << 20);
        server.write_all(&[0xff; 16]).await.unwrap();
        assert!(exchange(client).await.is_err());
    }

    #[tokio::test]
    async fn string_length_beyond_frame_is_rejected() {
        let (client, mut server) = duplex(1 << 20);
        let mut payload = Vec::new();
        VarInt(30_000).write_sync(&mut payload).unwrap();
        UncompressedPacket::new(0x00, payload)
            .write_async(&mut server)
            .await
            .unwrap();
        assert!(exchange(client).await.is_err());
    }

    #[test]
    fn missing_players_and_description_are_tolerated() {
        let s: Status = serde_json::from_str(r#"{"version":{"name":"x","protocol":1}}"#).unwrap();
        assert_eq!(s.players.online, 0);
        assert!(s.description.is_null());
    }

    #[test]
    fn malformed_player_fields_do_not_reject_the_server() {
        let s: Status = serde_json::from_value(json!({
            "version": { "name": "x", "protocol": 1 },
            "players": { "online": "many", "max": 20.9, "sample": [
                { "name": "ok", "id": "not-a-uuid" }, { "id": "no-name" }, 5
            ] },
            "favicon": 42,
        }))
        .unwrap();
        assert_eq!((s.players.online, s.players.max), (0, 20));
        assert_eq!(s.players.sample.len(), 1);
        assert!(s.favicon.is_none());
    }

    #[test]
    fn players_of_the_wrong_type_default() {
        let s: Status = serde_json::from_value(json!({
            "version": { "name": "x", "protocol": 1 }, "players": "hidden",
        }))
        .unwrap();
        assert_eq!(s.players.max, 0);
    }

    #[test]
    fn missing_version_is_rejected() {
        assert!(serde_json::from_str::<Status>(r#"{"players":{"online":1,"max":2}}"#).is_err());
    }

    /// Builds a `Status` from a `version.name` and an optional raw status body
    /// (merged in), so tests can focus on the fields the detector reads.
    fn status(version_name: &str, extra: serde_json::Value) -> Status {
        let mut body = json!({
            "players": { "online": 0, "max": 20 },
            "version": { "name": version_name, "protocol": 765 },
            "description": "",
        });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(body).expect("valid Status")
    }

    #[test]
    fn vanilla_plain_name_no_markers() {
        assert!(!status("1.20.1", json!({})).requires_mods());
    }

    #[test]
    fn loader_named_in_version_no_markers() {
        assert!(status("NeoForge 21.1", json!({})).requires_mods());
    }

    #[test]
    fn loader_named_but_server_side_only_is_cancelled() {
        let s = status(
            "Forge 1.20.1",
            json!({ "forgeData": { "channels": [
                { "res": "x:main", "version": "1", "required": false }
            ] } }),
        );
        assert!(!s.requires_mods());
    }

    #[test]
    fn plain_name_with_required_channel_needs_mods() {
        let s = status(
            "1.20.1",
            json!({ "forgeData": { "channels": [
                { "res": "x:main", "version": "1", "required": true }
            ] } }),
        );
        assert!(s.requires_mods());
    }

    #[test]
    fn plain_name_with_legacy_modinfo_needs_mods() {
        let s = status(
            "1.12.2",
            json!({ "modinfo": { "type": "FML", "modList": [
                { "modid": "forge", "version": "14.23" }
            ] } }),
        );
        assert!(s.requires_mods());
    }

    #[test]
    fn plain_name_with_truncated_fml3_needs_mods() {
        let s = status(
            "1.20.1",
            json!({ "forgeData": { "channels": [], "truncated": true, "d": "abc" } }),
        );
        assert!(s.requires_mods());
    }

    #[test]
    fn plain_name_with_empty_modinfo_modlist_is_not_modded() {
        let s = status(
            "1.21.1",
            json!({ "modinfo": { "type": "FML", "modList": [] } }),
        );
        assert!(!s.requires_mods());
    }

    /// Live probe — pings a real server and dumps the fields the detector reads,
    /// so we can see *why* it gets flagged. Ignored by default (needs network).
    /// Run with: `cargo test -p worker probe_real_server -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn probe_real_server() {
        let ip = "";
        let port = 25565;

        let (status, ping) = super::get_status(ip, port, None)
            .await
            .expect("status ping failed");

        eprintln!("=== {ip}:{port} (ping {ping:?}ms) ===");
        eprintln!("version.name     = {:?}", status.version.name);
        eprintln!("version.protocol = {}", status.version.protocol);
        eprintln!("forge_data       = {}", status.forge_data.is_some());
        eprintln!("modinfo          = {}", status.modinfo.is_some());
        if let Some(fd) = &status.forge_data {
            eprintln!(
                "forgeData JSON   = {}",
                serde_json::to_string_pretty(fd).unwrap()
            );
        }
        if let Some(mi) = &status.modinfo {
            eprintln!(
                "modinfo JSON     = {}",
                serde_json::to_string_pretty(mi).unwrap()
            );
        }
        eprintln!("is_server_side_only = {}", status.is_server_side_only());
        eprintln!(">>> requires_mods   = {}", status.requires_mods());
    }
}
