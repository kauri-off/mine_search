use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use anyhow::{Context, bail, ensure};
use mc_protocol::{packet::UncompressedPacket, ser::deserialize_string_with_max, varint::VarInt};
use proto::worker::{
    AdvancedProbeCompleted, AdvancedProbeFailure, AdvancedProbeOutcome as ProbeOutcome,
    ProbePermission, ProbePermissionsCompleted, ProbeProfileIdentity,
};
use serde::Deserialize;
use tokio::{io::AsyncReadExt, net::TcpStream, time::timeout};
use worker::probe_profiles::{MinecraftProfile, find_synthetic_profile};

use crate::{
    engine::Engine,
    packets::{c2s, decode_frame, read_frame, read_frame_body, s2c},
    report::is_local_error,
};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProbeAttempt {
    outcome: ProbeOutcome,
    permission_level: Option<u8>,
}

#[derive(Clone, Copy)]
enum ProbeGoal {
    Entry,
    Permission,
}

struct TargetProbe<'a> {
    status: Option<StatusVersion>,
    attempts: Vec<(&'a MinecraftProfile, ProbeAttempt)>,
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

pub(crate) async fn check(
    engine: &Engine,
    ip: &str,
    port: i32,
    [known, fresh]: [&ProbeProfileIdentity; 2],
) -> Result<AdvancedProbeCompleted, AdvancedProbeFailure> {
    let known =
        MinecraftProfile::from_wire(known).map_err(|_| AdvancedProbeFailure::WorkerError)?;
    let fresh =
        MinecraftProfile::from_wire(fresh).map_err(|_| AdvancedProbeFailure::WorkerError)?;
    let known = find_synthetic_profile(&known).ok_or(AdvancedProbeFailure::WorkerError)?;
    let fresh = find_synthetic_profile(&fresh).ok_or(AdvancedProbeFailure::WorkerError)?;
    if known == fresh {
        return Err(AdvancedProbeFailure::WorkerError);
    }
    let result = probe(engine, ip, port, &[known, fresh], ProbeGoal::Entry).await?;
    let [(_, known), (_, fresh)] = result
        .attempts
        .try_into()
        .map_err(|_| AdvancedProbeFailure::WorkerError)?;
    let (version_name, protocol) = result
        .status
        .map(|status| (Some(status.name), Some(status.protocol)))
        .unwrap_or_default();
    Ok(AdvancedProbeCompleted {
        version_name,
        protocol,
        known_outcome: known.outcome as i32,
        fresh_outcome: fresh.outcome as i32,
    })
}

pub(crate) async fn refresh_permissions(
    engine: &Engine,
    ip: &str,
    port: i32,
    profiles: &[ProbeProfileIdentity],
) -> Result<ProbePermissionsCompleted, AdvancedProbeFailure> {
    let mut approved = Vec::new();
    for profile in profiles
        .iter()
        .filter_map(|profile| MinecraftProfile::from_wire(profile).ok())
        .filter_map(|profile| find_synthetic_profile(&profile))
    {
        if !approved.contains(&profile) {
            approved.push(profile);
        }
    }
    if approved.is_empty() {
        return Ok(ProbePermissionsCompleted::default());
    }
    let result = probe(engine, ip, port, &approved, ProbeGoal::Permission).await?;
    let observations = result
        .attempts
        .into_iter()
        .filter_map(|(profile, attempt)| {
            attempt.permission_level.map(|level| ProbePermission {
                profile: Some(profile.to_wire()),
                permission_level: Some(level.into()),
            })
        })
        .collect();
    Ok(ProbePermissionsCompleted { observations })
}

async fn probe<'a>(
    engine: &Engine,
    ip: &str,
    port: i32,
    profiles: &[&'a MinecraftProfile],
    goal: ProbeGoal,
) -> Result<TargetProbe<'a>, AdvancedProbeFailure> {
    let addr: Ipv4Addr = ip
        .parse()
        .map_err(|_| AdvancedProbeFailure::TargetRejected)?;
    let port = engine
        .admit_target(ip, port)
        .ok_or(AdvancedProbeFailure::TargetRejected)?;
    probe_target(
        SocketAddrV4::new(addr, port),
        || !engine.excludes(addr),
        profiles,
        goal,
    )
    .await
}

async fn probe_target<'a>(
    target: SocketAddrV4,
    allowed: impl Fn() -> bool,
    profiles: &[&'a MinecraftProfile],
    goal: ProbeGoal,
) -> Result<TargetProbe<'a>, AdvancedProbeFailure> {
    let status = match timeout(STATUS_TIMEOUT, read_status(target)).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) if is_local_error(&error) => return Err(AdvancedProbeFailure::WorkerError),
        _ => {
            let unavailable = ProbeAttempt {
                outcome: ProbeOutcome::Unavailable,
                permission_level: None,
            };
            return Ok(TargetProbe {
                status: None,
                attempts: profiles
                    .iter()
                    .map(|&profile| (profile, unavailable))
                    .collect(),
            });
        }
    };
    let protocol = Protocol::for_number(status.protocol);
    let mut attempts = Vec::with_capacity(profiles.len());
    for &profile in profiles {
        let attempt = match &protocol {
            Some(protocol) if allowed() => probe_profile(target, protocol, profile, goal).await,
            Some(_) => return Err(AdvancedProbeFailure::TargetRejected),
            None => ProbeAttempt {
                outcome: ProbeOutcome::Unsupported,
                permission_level: None,
            },
        };
        attempts.push((profile, attempt));
    }
    Ok(TargetProbe {
        status: Some(status),
        attempts,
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
    profile: &MinecraftProfile,
    goal: ProbeGoal,
) -> ProbeAttempt {
    let mut attempt = ProbeAttempt {
        outcome: ProbeOutcome::Unavailable,
        permission_level: None,
    };
    let _ = timeout(
        ATTEMPT_TIMEOUT,
        run_attempt(target, protocol, profile, goal, &mut attempt),
    )
    .await;
    attempt
}

async fn run_attempt(
    target: SocketAddrV4,
    protocol: &Protocol,
    profile: &MinecraftProfile,
    goal: ProbeGoal,
    attempt: &mut ProbeAttempt,
) -> anyhow::Result<()> {
    let mut stream = TcpStream::connect(target).await?;
    send_handshake(&mut stream, target, protocol.number, 2).await?;
    c2s::LoginStart { profile }
        .raw_by_protocol(protocol.number)?
        .write_async(&mut stream)
        .await?;

    let mut threshold = None;
    attempt.outcome = read_login(&mut stream, protocol, profile, &mut threshold).await?;
    if attempt.outcome != ProbeOutcome::ProfileOnly {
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
                    return observe_play(&mut stream, threshold, protocol, goal, attempt).await;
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
                    attempt.outcome = ProbeOutcome::Refused;
                    return Ok(());
                }
                ConfigurationAction::Unsupported => {
                    attempt.outcome = ProbeOutcome::Unsupported;
                    return Ok(());
                }
            }
        }
        return Ok(());
    }

    observe_play(&mut stream, threshold, protocol, goal, attempt).await
}

async fn read_login(
    stream: &mut TcpStream,
    protocol: &Protocol,
    profile: &MinecraftProfile,
    threshold: &mut Option<i32>,
) -> anyhow::Result<ProbeOutcome> {
    let mut packet = decode_frame(&read_frame(stream).await?, None)?;
    if protocol.compression && packet.packet_id == s2c::SetCompression::PACKET_ID {
        let compression: s2c::SetCompression = packet.deserialize_payload()?;
        *threshold = Some(compression.threshold.0);
        packet = decode_frame(&read_frame(stream).await?, *threshold)?;
    }

    match packet.packet_id {
        s2c::LoginDisconnect::PACKET_ID => {
            validate_disconnect(false, &packet.payload)?;
            Ok(ProbeOutcome::Refused)
        }
        s2c::EncryptionRequest::PACKET_ID => encryption_outcome(protocol.number, &packet.payload),
        s2c::LoginFinished::PACKET_ID => {
            Ok(if protocol.profile.matches(&packet.payload, profile)? {
                ProbeOutcome::ProfileOnly
            } else {
                ProbeOutcome::Unsupported
            })
        }
        _ => Ok(ProbeOutcome::Unsupported),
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

fn encryption_outcome(protocol: i32, mut payload: &[u8]) -> anyhow::Result<ProbeOutcome> {
    ensure!(!payload.is_empty(), "empty encryption request");
    if protocol < 766 {
        return Ok(ProbeOutcome::AuthenticationRequired);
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
        [0] => Ok(ProbeOutcome::Unsupported),
        [1] => Ok(ProbeOutcome::AuthenticationRequired),
        _ => anyhow::bail!("invalid authentication flag"),
    }
}

async fn observe_play(
    stream: &mut TcpStream,
    threshold: Option<i32>,
    protocol: &Protocol,
    goal: ProbeGoal,
    attempt: &mut ProbeAttempt,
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
                attempt.outcome = ProbeOutcome::Refused;
            }
            return Ok(());
        }
        if Some(packet.packet_id) == packets.reconfigure {
            if own_entity_id.is_none() {
                attempt.outcome = ProbeOutcome::Unsupported;
            }
            return Ok(());
        }
        if packet.packet_id == packets.join && own_entity_id.is_none() {
            own_entity_id = Some(packets.login.entity_id(&packet.payload)?);
            attempt.outcome = ProbeOutcome::EnteredPlay;
            if matches!(goal, ProbeGoal::Entry) || packets.entity_event.is_none() {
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
