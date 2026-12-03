use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use anyhow::{Context, bail, ensure};
use mc_protocol::{packet::UncompressedPacket, ser::deserialize_string_with_max, varint::VarInt};
use serde::Deserialize;
use tokio::{io::AsyncReadExt, net::TcpStream, time::timeout};
use uuid::Uuid;

use crate::packets::{c2s, decode_frame, read_frame, read_frame_body, s2c};

mod play_login;
#[cfg(test)]
mod tests;
mod versions;

use self::versions::{ConfigurationAction, Protocol};

const STATUS_TIMEOUT: Duration = Duration::from_secs(3);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);

// See docs/adr/0008-minecraft-probe-compatibility.md#advanced-configuration-and-play-frame-limits
const MAX_ADVANCED_FRAME_LENGTH_BYTES: usize = 3;
const MAX_ADVANCED_FRAME_LEN: usize = (1 << (7 * MAX_ADVANCED_FRAME_LENGTH_BYTES)) - 1;
const MAX_LEGACY_PLAY_INFLATED_LEN: usize = 1 << 21;
const MAX_ADVANCED_INFLATED_LEN: usize = 1 << 23;
const MAX_ADVANCED_FRAMES_PER_PHASE: usize = 128;

struct SyntheticProfile {
    name: &'static str,
    uuid: Uuid,
}

const KNOWN_PROFILE: SyntheticProfile = SyntheticProfile {
    name: "MineSearchKnown",
    uuid: Uuid::from_u128(0x1553e2f8_8d66_3c59_9297_b9c9b45c8d06),
};

const FRESH_PROFILE: SyntheticProfile = SyntheticProfile {
    name: "MineSearchFresh",
    uuid: Uuid::from_u128(0x31ac7755_b384_3286_84f4_524147335052),
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalProbeResult {
    pub version: String,
    pub protocol: i32,
    /// Uses the reserved synthetic profile MineSearchKnown.
    pub known_profile: LocalProbeAttempt,
    /// Uses the reserved synthetic profile MineSearchFresh.
    pub fresh_profile: LocalProbeAttempt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalProbeAttempt {
    pub outcome: LocalProbeOutcome,
    /// The observed permission level of this synthetic player, when available.
    pub permission_level: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalProbeOutcome {
    /// The server sent the Play login packet for the synthetic player.
    EnteredPlay,
    /// The server sent a disconnect before Play admission.
    Refused,
    /// The server requested login encryption.
    AuthenticationRequired,
    /// The strongest admission evidence was a matching Login Success profile.
    ProfileOnly,
    /// The attempt ended without a usable login or Play response.
    Unavailable,
    /// The advertised protocol or a required exchange is unsupported.
    Unsupported,
}

#[derive(Deserialize)]
struct StatusResponse {
    version: StatusVersion,
}

#[derive(Deserialize)]
struct StatusVersion {
    name: String,
    protocol: i32,
}

/// Runs the Advanced probe on the loopback interface for local development.
pub async fn probe_local(port: u16) -> anyhow::Result<LocalProbeResult> {
    probe_configured_target(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await
}

/// Runs the Advanced probe on an IPv4 target explicitly provisioned by the deployer.
pub async fn probe_configured_target(target: SocketAddrV4) -> anyhow::Result<LocalProbeResult> {
    ensure!(target.port() != 0, "probe target port must be nonzero");
    let status = timeout(STATUS_TIMEOUT, read_status(target))
        .await
        .context("Advanced status request timed out")??;
    let (known_profile, fresh_profile) = match Protocol::for_number(status.protocol) {
        Some(protocol) => {
            let known = probe_profile(target, &protocol, KNOWN_PROFILE).await;
            let fresh = probe_profile(target, &protocol, FRESH_PROFILE).await;
            (known, fresh)
        }
        None => {
            let unsupported = LocalProbeAttempt {
                outcome: LocalProbeOutcome::Unsupported,
                permission_level: None,
            };
            (unsupported, unsupported)
        }
    };
    Ok(LocalProbeResult {
        version: status.name,
        protocol: status.protocol,
        known_profile,
        fresh_profile,
    })
}

async fn read_status(target: SocketAddrV4) -> anyhow::Result<StatusVersion> {
    let mut stream = TcpStream::connect(target).await?;
    send_handshake(&mut stream, target, 765, 1).await?;
    UncompressedPacket::from_packet(&c2s::StatusRequest {})?
        .write_async(&mut stream)
        .await?;

    let packet = decode_frame(&read_frame(&mut stream).await?, None)?;
    ensure!(
        packet.packet_id == s2c::StatusResponse::PACKET_ID,
        "unexpected status packet"
    );
    let response: s2c::StatusResponse = packet.deserialize_payload()?;
    let status: StatusResponse = serde_json::from_str(&response.response)?;

    let ping = c2s::PingRequest {
        timestamp: rand::random(),
    };
    UncompressedPacket::from_packet(&ping)?
        .write_async(&mut stream)
        .await?;
    let pong = decode_frame(&read_frame(&mut stream).await?, None)?;
    ensure!(
        pong.packet_id == s2c::PongResponse::PACKET_ID && pong.payload.len() == 8,
        "expected status pong"
    );
    let pong: s2c::PongResponse = pong.deserialize_payload()?;
    ensure!(pong.timestamp == ping.timestamp, "status pong mismatch");

    Ok(status.version)
}

async fn send_handshake(
    stream: &mut TcpStream,
    target: SocketAddrV4,
    protocol: i32,
    intent: i32,
) -> anyhow::Result<()> {
    UncompressedPacket::from_packet(&c2s::Handshake {
        protocol_version: VarInt(protocol),
        server_address: target.ip().to_string(),
        server_port: target.port(),
        intent: VarInt(intent),
    })?
    .write_async(stream)
    .await?;
    Ok(())
}

async fn probe_profile(
    target: SocketAddrV4,
    protocol: &Protocol,
    profile: SyntheticProfile,
) -> LocalProbeAttempt {
    let mut attempt = LocalProbeAttempt {
        outcome: LocalProbeOutcome::Unavailable,
        permission_level: None,
    };
    let _ = timeout(
        ATTEMPT_TIMEOUT,
        run_attempt(target, protocol, profile, &mut attempt),
    )
    .await;
    attempt
}

async fn run_attempt(
    target: SocketAddrV4,
    protocol: &Protocol,
    profile: SyntheticProfile,
    attempt: &mut LocalProbeAttempt,
) -> anyhow::Result<()> {
    let mut stream = TcpStream::connect(target).await?;
    send_handshake(&mut stream, target, protocol.number, 2).await?;
    c2s::LoginStart {
        name: profile.name.into(),
        uuid: profile.uuid,
    }
    .raw_by_protocol(protocol.number)?
    .write_async(&mut stream)
    .await?;

    let mut threshold = None;
    attempt.outcome = read_login(&mut stream, protocol, profile, &mut threshold).await?;
    if attempt.outcome != LocalProbeOutcome::ProfileOnly {
        return Ok(());
    }

    if let Some(configuration) = protocol.configuration {
        send_packet(&mut stream, threshold, 0x03, vec![]).await?;

        for _ in 0..MAX_ADVANCED_FRAMES_PER_PHASE {
            let packet =
                read_advanced_packet(&mut stream, threshold, MAX_ADVANCED_INFLATED_LEN).await?;
            match configuration.action(packet.packet_id) {
                ConfigurationAction::Skip => {}
                ConfigurationAction::Finish(id) => {
                    ensure!(packet.payload.is_empty(), "invalid configuration finish");
                    send_packet(&mut stream, threshold, id, vec![]).await?;
                    return observe_play(&mut stream, threshold, protocol, attempt).await;
                }
                ConfigurationAction::KeepAlive(id) => {
                    ensure!(packet.payload.len() == 8, "invalid configuration keepalive");
                    send_packet(&mut stream, threshold, id, packet.payload).await?;
                }
                ConfigurationAction::Ping(id) => {
                    ensure!(packet.payload.len() == 4, "invalid configuration ping");
                    send_packet(&mut stream, threshold, id, packet.payload).await?;
                }
                ConfigurationAction::SelectKnownPacks(id) => {
                    send_packet(&mut stream, threshold, id, vec![0]).await?;
                }
                ConfigurationAction::Disconnect => {
                    validate_disconnect(protocol.number >= 765, &packet.payload)?;
                    attempt.outcome = LocalProbeOutcome::Refused;
                    return Ok(());
                }
                ConfigurationAction::Unsupported => {
                    attempt.outcome = LocalProbeOutcome::Unsupported;
                    return Ok(());
                }
            }
        }
        return Ok(());
    }

    observe_play(&mut stream, threshold, protocol, attempt).await
}

async fn read_login(
    stream: &mut TcpStream,
    protocol: &Protocol,
    profile: SyntheticProfile,
    threshold: &mut Option<i32>,
) -> anyhow::Result<LocalProbeOutcome> {
    let mut packet = decode_frame(&read_frame(stream).await?, None)?;
    if protocol.compression && packet.packet_id == s2c::SetCompression::PACKET_ID {
        let compression: s2c::SetCompression = packet.deserialize_payload()?;
        *threshold = Some(compression.threshold.0);
        packet = decode_frame(&read_frame(stream).await?, *threshold)?;
    }

    match packet.packet_id {
        s2c::LoginDisconnect::PACKET_ID => {
            validate_disconnect(false, &packet.payload)?;
            Ok(LocalProbeOutcome::Refused)
        }
        s2c::EncryptionRequest::PACKET_ID => encryption_outcome(protocol.number, &packet.payload),
        s2c::LoginFinished::PACKET_ID => {
            Ok(if protocol.profile.matches(&packet.payload, profile)? {
                LocalProbeOutcome::ProfileOnly
            } else {
                LocalProbeOutcome::Unsupported
            })
        }
        _ => Ok(LocalProbeOutcome::Unsupported),
    }
}

fn validate_disconnect(nbt: bool, mut payload: &[u8]) -> anyhow::Result<()> {
    if nbt {
        return play_login::validate_nbt_component(payload);
    }
    let length = usize::try_from(VarInt::read_sync(&mut payload)?.0)?;
    ensure!(length == payload.len(), "invalid JSON component length");
    let component: serde_json::Value = serde_json::from_slice(payload)?;
    ensure!(!component.is_null(), "null JSON component");
    Ok(())
}

fn encryption_outcome(protocol: i32, mut payload: &[u8]) -> anyhow::Result<LocalProbeOutcome> {
    ensure!(!payload.is_empty(), "empty encryption request");
    if protocol < 766 {
        return Ok(LocalProbeOutcome::AuthenticationRequired);
    }

    deserialize_string_with_max(&mut payload, 20)?;
    for _ in 0..2 {
        let length = usize::try_from(VarInt::read_sync(&mut payload)?.0)?;
        ensure!(length > 0, "empty encryption request field");
        payload = payload
            .get(length..)
            .context("truncated encryption request")?;
    }
    match payload {
        [0] => Ok(LocalProbeOutcome::Unsupported),
        [1] => Ok(LocalProbeOutcome::AuthenticationRequired),
        _ => anyhow::bail!("invalid authentication flag"),
    }
}

async fn observe_play(
    stream: &mut TcpStream,
    threshold: Option<i32>,
    protocol: &Protocol,
    attempt: &mut LocalProbeAttempt,
) -> anyhow::Result<()> {
    let packets = protocol.play;
    let max_inflated_len = if protocol.number <= 754 {
        MAX_LEGACY_PLAY_INFLATED_LEN
    } else {
        MAX_ADVANCED_INFLATED_LEN
    };
    let mut own_entity_id = None;
    for _ in 0..MAX_ADVANCED_FRAMES_PER_PHASE {
        let packet = read_advanced_packet(stream, threshold, max_inflated_len).await?;
        if packet.packet_id == packets.disconnect {
            if own_entity_id.is_none() {
                validate_disconnect(protocol.number >= 765, &packet.payload)?;
                attempt.outcome = LocalProbeOutcome::Refused;
            }
            return Ok(());
        }
        if Some(packet.packet_id) == packets.reconfigure {
            if own_entity_id.is_none() {
                attempt.outcome = LocalProbeOutcome::Unsupported;
            }
            return Ok(());
        }
        if packet.packet_id == packets.join && own_entity_id.is_none() {
            own_entity_id = Some(packets.login.entity_id(&packet.payload)?);
            attempt.outcome = LocalProbeOutcome::EnteredPlay;
            if packets.entity_event.is_none() {
                return Ok(());
            }
        } else if Some(packet.packet_id) == packets.entity_event
            && let [a, b, c, d, level @ 24..=28] = packet.payload[..]
            && own_entity_id == Some(i32::from_be_bytes([a, b, c, d]))
        {
            attempt.permission_level = Some(level - 24);
            return Ok(());
        }
    }
    Ok(())
}

async fn read_advanced_packet(
    stream: &mut TcpStream,
    threshold: Option<i32>,
    max_inflated_len: usize,
) -> anyhow::Result<UncompressedPacket> {
    let length = read_advanced_frame_length(stream).await?;
    let frame = read_frame_body(stream, length, MAX_ADVANCED_FRAME_LEN).await?;
    if threshold.is_some_and(|value| value >= 0) {
        let declared = VarInt::read_sync(&mut frame.data.as_slice())
            .context("reading Advanced packet data length")?
            .0;
        ensure!(
            usize::try_from(declared).is_ok_and(|length| length <= max_inflated_len),
            "invalid Advanced packet data length {declared}"
        );
    }
    Ok(frame.into_uncompressed(threshold)?)
}

async fn read_advanced_frame_length(stream: &mut TcpStream) -> anyhow::Result<i32> {
    let mut length = 0;
    for index in 0..MAX_ADVANCED_FRAME_LENGTH_BYTES {
        let byte = stream
            .read_u8()
            .await
            .context("reading Advanced frame length")?;
        length |= i32::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Ok(length);
        }
    }
    bail!("Advanced frame length prefix exceeds {MAX_ADVANCED_FRAME_LENGTH_BYTES} bytes");
}

async fn send_packet(
    stream: &mut TcpStream,
    threshold: Option<i32>,
    id: i32,
    payload: Vec<u8>,
) -> anyhow::Result<()> {
    UncompressedPacket::new(id, payload)
        .to_raw_packet_compressed(threshold)?
        .write_async(stream)
        .await?;
    Ok(())
}
