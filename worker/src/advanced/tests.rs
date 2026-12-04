use mc_protocol::{
    compression::compress_zlib,
    packet::RawPacket,
    ser::{Serialize, deserialize_string_with_max},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use worker::probe_profiles::SYNTHETIC_PROFILES;

use super::*;

const FIRST_PROFILE: SyntheticProfile = SYNTHETIC_PROFILES[0];
const SECOND_PROFILE: SyntheticProfile = SYNTHETIC_PROFILES[1];

async fn read_packet(stream: &mut TcpStream, threshold: Option<i32>, id: i32) -> Vec<u8> {
    let packet = RawPacket::read_async(stream)
        .await
        .unwrap()
        .into_uncompressed(threshold)
        .unwrap();
    assert_eq!(packet.packet_id, id);
    packet.payload
}

async fn accept_login(listener: &TcpListener, profile: SyntheticProfile) -> TcpStream {
    accept_login_for_version(listener, profile, 765).await
}

async fn accept_login_for_version(
    listener: &TcpListener,
    profile: SyntheticProfile,
    protocol: i32,
) -> TcpStream {
    let (mut stream, _) = listener.accept().await.unwrap();
    let handshake = read_packet(&mut stream, None, 0).await;
    let mut payload = handshake.as_slice();
    assert_eq!(VarInt::read_sync(&mut payload).unwrap().0, protocol);
    assert_eq!(
        deserialize_string_with_max(&mut payload, 255).unwrap(),
        "127.0.0.1"
    );
    let (port, intent) = payload.split_at(2);
    assert_eq!(port, listener.local_addr().unwrap().port().to_be_bytes());
    assert_eq!(intent, [2]);

    let login = read_packet(&mut stream, None, 0).await;
    let mut payload = login.as_slice();
    assert_eq!(
        deserialize_string_with_max(&mut payload, 16).unwrap(),
        profile.name
    );
    match protocol {
        340 => assert!(payload.is_empty()),
        759 => assert_eq!(payload, [0]),
        765 => assert_eq!(payload, profile.uuid.as_bytes()),
        _ => unreachable!(),
    }
    stream
}

const PLAY_LOGIN_1_20_4: &[u8] = b"\x00\x00\x00\x2a\x00\x01\x13minecraft:overworld\x04\x03\x03\x00\x01\x00\x13minecraft:overworld\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x00\x00\xff\x00\x00\x00\x00";

async fn finish_configuration(stream: &mut TcpStream, threshold: Option<i32>) {
    send_packet(stream, threshold, 2, vec![]).await.unwrap();
    assert!(read_packet(stream, threshold, 2).await.is_empty());
}

async fn send_join_and_entity_event(
    stream: &mut TcpStream,
    threshold: Option<i32>,
    join_id: i32,
    login: &[u8],
    event_id: i32,
) {
    let mut frames = Vec::new();
    for (id, payload) in [(join_id, login), (event_id, &[0, 0, 0, 42, 27][..])] {
        UncompressedPacket::new(id, payload.to_vec())
            .to_raw_packet_compressed(threshold)
            .unwrap()
            .write_sync(&mut frames)
            .unwrap();
    }
    stream.write_all(&frames).await.unwrap();
}

async fn accept_profile(stream: &mut TcpStream, threshold: Option<i32>, profile: SyntheticProfile) {
    let mut payload = profile.uuid.as_bytes().to_vec();
    profile.name.serialize(&mut payload).unwrap();
    payload.push(0);
    send_packet(stream, threshold, 2, payload).await.unwrap();
    assert!(read_packet(stream, threshold, 3).await.is_empty());
}

async fn listen() -> (TcpListener, SocketAddrV4) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let std::net::SocketAddr::V4(target) = listener.local_addr().unwrap() else {
        unreachable!();
    };
    (listener, target)
}

async fn reply_status(listener: &TcpListener, protocol: i32) {
    let (mut stream, _) = listener.accept().await.unwrap();
    let _ = read_packet(&mut stream, None, 0).await;
    assert!(read_packet(&mut stream, None, 0).await.is_empty());
    let mut status = Vec::new();
    format!(r#"{{"version":{{"name":"Fixture","protocol":{protocol}}}}}"#)
        .serialize(&mut status)
        .unwrap();
    send_packet(&mut stream, None, 0, status).await.unwrap();
    let ping = read_packet(&mut stream, None, 1).await;
    assert_eq!(ping.len(), 8);
    send_packet(&mut stream, None, 1, ping).await.unwrap();
}

#[tokio::test]
async fn advanced_checks_reject_invalid_profile_selections() {
    use crate::engine::tests::{rc, test_engine};

    let (engine, _) = test_engine(rc(false, 0), &[]);
    let first = FIRST_PROFILE.to_wire();
    let second = SECOND_PROFILE.to_wire();
    assert_eq!(
        check(
            &engine,
            "127.0.0.1",
            25565,
            std::slice::from_ref(&first),
            false
        )
        .await,
        Err(AdvancedProbeFailure::WorkerError)
    );
    assert_eq!(
        check(
            &engine,
            "224.0.0.1",
            25565,
            std::slice::from_ref(&first),
            true
        )
        .await,
        Err(AdvancedProbeFailure::TargetRejected)
    );
    let mismatched = AdvancedProbeProfile {
        nick: first.nick.clone(),
        uuid: second.uuid.clone(),
    };
    let unapproved = AdvancedProbeProfile {
        nick: "FixturePlayer".into(),
        uuid: first.uuid.clone(),
    };
    let malformed = AdvancedProbeProfile {
        uuid: vec![0; 15],
        ..first.clone()
    };
    for profiles in [
        vec![],
        vec![malformed],
        vec![unapproved],
        vec![first.clone(), mismatched],
        vec![first.clone(), first.clone()],
        vec![first.clone(), second, first],
    ] {
        assert_eq!(
            check(&engine, "127.0.0.1", 25565, &profiles, true).await,
            Err(AdvancedProbeFailure::WorkerError)
        );
    }
}

#[tokio::test]
async fn permission_refresh_logs_in_only_with_the_requested_builtin() {
    use crate::engine::tests::{rc, test_engine};

    let (engine, _) = test_engine(rc(false, 0), &[]);
    for profile in [FIRST_PROFILE, SECOND_PROFILE] {
        let (listener, target) = listen().await;
        let fixture = async {
            reply_status(&listener, 765).await;
            let mut stream = accept_login(&listener, profile).await;
            accept_profile(&mut stream, None, profile).await;
            finish_configuration(&mut stream, None).await;
            send_packet(&mut stream, None, 0x29, PLAY_LOGIN_1_20_4.to_vec())
                .await
                .unwrap();
            send_packet(&mut stream, None, 0x1d, vec![0, 0, 0, 42, 24])
                .await
                .unwrap();
            assert!(
                timeout(Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
        };
        let ip = target.ip().to_string();
        let profiles = [profile.to_wire()];
        let (result, server) = tokio::join!(
            check(&engine, &ip, target.port().into(), &profiles, true),
            timeout(ATTEMPT_TIMEOUT, fixture),
        );
        server.unwrap();
        let result = result.unwrap();
        let [attempt]: [AdvancedProbeAttempt; 1] = result.attempts.try_into().unwrap();
        assert_eq!(attempt.outcome(), ProbeOutcome::EnteredPlay);
        assert_eq!(attempt.permission_level, Some(0));
    }
}

#[tokio::test]
async fn only_the_joined_entity_supplies_a_permission_level() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, FIRST_PROFILE).await;
        send_packet(&mut stream, None, 3, vec![0]).await.unwrap();
        let compression = Some(0);
        accept_profile(&mut stream, compression, FIRST_PROFILE).await;

        send_packet(&mut stream, compression, 2, vec![])
            .await
            .unwrap();
        assert!(read_packet(&mut stream, compression, 2).await.is_empty());

        send_packet(&mut stream, compression, 0x1d, vec![0, 0, 0, 42, 28])
            .await
            .unwrap();
        send_packet(&mut stream, compression, 0x29, PLAY_LOGIN_1_20_4.to_vec())
            .await
            .unwrap();
        send_packet(&mut stream, compression, 0x1d, vec![0, 0, 0, 43, 27])
            .await
            .unwrap();
        send_packet(&mut stream, compression, 0x1d, vec![0, 0, 0, 42, 24])
            .await
            .unwrap();
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FIRST_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::EnteredPlay);
    assert_eq!(result.permission_level, Some(0));
}

#[tokio::test]
async fn profile_and_configuration_without_play_provide_no_join_evidence() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, FIRST_PROFILE).await;
        accept_profile(&mut stream, None, FIRST_PROFILE).await;
        send_packet(&mut stream, None, 2, vec![]).await.unwrap();
        assert!(read_packet(&mut stream, None, 2).await.is_empty());
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FIRST_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::ProfileOnly);
    assert_eq!(result.permission_level, None);
}

#[tokio::test]
async fn unsupported_configuration_ends_without_play() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, SECOND_PROFILE).await;
        accept_profile(&mut stream, None, SECOND_PROFILE).await;
        send_packet(&mut stream, None, 0x7f, vec![]).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, SECOND_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::Unsupported);
    assert_eq!(result.permission_level, None);
}

#[tokio::test]
async fn encryption_request_ends_without_a_response() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, SECOND_PROFILE).await;
        let request = vec![0, 3, 1, 2, 3, 4, 1, 2, 3, 4];
        send_packet(&mut stream, None, 1, request).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, SECOND_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::AuthenticationRequired);
    assert_eq!(result.permission_level, None);
}

#[test]
fn encrypted_login_without_authentication_is_unsupported() {
    let mut request = vec![0, 3, 1, 2, 3, 4, 1, 2, 3, 4, 0];
    assert_eq!(
        encryption_outcome(766, &request).unwrap(),
        ProbeOutcome::Unsupported
    );
    *request.last_mut().unwrap() = 1;
    assert_eq!(
        encryption_outcome(766, &request).unwrap(),
        ProbeOutcome::AuthenticationRequired
    );
    request.pop();
    assert!(encryption_outcome(766, &request).is_err());
}

#[test]
fn configuration_resource_pack_offers_are_unsupported() {
    for (number, packet) in [
        (764, 6),
        (765, 7),
        (766, 9),
        (767, 9),
        (768, 9),
        (774, 9),
        (775, 9),
        (776, 9),
    ] {
        let configuration = Protocol::for_number(number).unwrap().configuration.unwrap();
        assert!(matches!(
            configuration.action(packet),
            ConfigurationAction::Unsupported
        ));
    }
}

#[tokio::test]
async fn unsupported_version_ends_after_status_and_pong() {
    let (listener, target) = listen().await;
    let (result, server) = tokio::join!(
        probe_target(target, || true, &[FIRST_PROFILE, SECOND_PROFILE]),
        timeout(ATTEMPT_TIMEOUT, reply_status(&listener, 99999))
    );
    server.unwrap();
    let result = result.unwrap();
    assert_eq!(result.version_name.as_deref(), Some("Fixture"));
    assert_eq!(result.protocol, Some(99999));
    assert_eq!(result.attempts.len(), 2);
    for attempt in result.attempts {
        assert_eq!(attempt.outcome(), ProbeOutcome::Unsupported);
        assert_eq!(attempt.permission_level, None);
    }
}

#[tokio::test]
async fn malformed_play_login_cannot_assign_permissions() {
    let mut overlong = PLAY_LOGIN_1_20_4.to_vec();
    overlong.push(0);
    let mut invalid_identifier = PLAY_LOGIN_1_20_4.to_vec();
    invalid_identifier[7] = b'M';
    for login in [
        &PLAY_LOGIN_1_20_4[..10],
        &PLAY_LOGIN_1_20_4[..PLAY_LOGIN_1_20_4.len() - 1],
        &overlong,
        &invalid_identifier,
    ] {
        let (listener, target) = listen().await;
        let fixture = async {
            let mut stream = accept_login(&listener, FIRST_PROFILE).await;
            accept_profile(&mut stream, None, FIRST_PROFILE).await;
            finish_configuration(&mut stream, None).await;
            send_join_and_entity_event(&mut stream, None, 0x29, login, 0x1d).await;
        };
        let protocol = Protocol::for_number(765).unwrap();
        let (result, server) = tokio::join!(
            probe_profile(target, &protocol, FIRST_PROFILE),
            timeout(ATTEMPT_TIMEOUT, fixture)
        );
        server.unwrap();
        assert_eq!(result.outcome, ProbeOutcome::ProfileOnly);
        assert_eq!(result.permission_level, None);
    }
}

#[test]
fn disconnect_requires_the_complete_component_for_its_encoding() {
    assert!(validate_disconnect(false, b"\x03\"x\"").is_ok());
    assert!(validate_disconnect(false, b"\x04\"x\"").is_err());
    assert!(validate_disconnect(false, b"\x04null").is_err());
    assert!(validate_disconnect(true, b"\x08\x00\x01x").is_ok());
    assert!(validate_disconnect(true, b"\x08\x00\x02x").is_err());
    assert!(validate_disconnect(true, b"\x08\x00\x02\xc2X").is_err());
    assert!(validate_disconnect(true, b"\x08\x00\x02\xc0\x80").is_ok());
    assert!(validate_disconnect(true, b"\x0a\x08\x00\x02\xc2X\x00\x01x\x00").is_err());
    assert!(validate_disconnect(true, b"\x0a\x08\x00\x04text\x00\x01x").is_err());
    assert!(validate_disconnect(true, b"\x0a\x08\x00\x04text\x00\x01x\x00").is_ok());
}

#[test]
fn dot_dot_namespace_is_rejected_from_26_1_2() {
    let mut payload = vec![0, 0, 0, 42, 0, 1];
    "minecraft:overworld".serialize(&mut payload).unwrap();
    payload.extend_from_slice(&[4, 3, 3, 0, 1, 0, 0]);
    "..:overworld".serialize(&mut payload).unwrap();
    payload.extend_from_slice(&[0; 8]);
    payload.extend_from_slice(&[0, 255, 0, 0, 0, 0, 63, 0]);
    let play_1_21_11 = Protocol::for_number(774).unwrap().play.login;
    let play_26_1_2 = Protocol::for_number(775).unwrap().play.login;
    assert_eq!(play_1_21_11.entity_id(&payload).unwrap(), 42);
    assert!(play_26_1_2.entity_id(&payload).is_err());
}

#[tokio::test]
async fn truncated_disconnect_cannot_confirm_refusal() {
    for (entered_configuration, disconnect_id) in [(false, 0x01), (true, 0x1b)] {
        let (listener, target) = listen().await;
        let fixture = async {
            let mut stream = accept_login(&listener, SECOND_PROFILE).await;
            accept_profile(&mut stream, None, SECOND_PROFILE).await;
            if entered_configuration {
                finish_configuration(&mut stream, None).await;
            }
            send_packet(&mut stream, None, disconnect_id, b"\x08\x00\x02x".to_vec())
                .await
                .unwrap();
        };
        let protocol = Protocol::for_number(765).unwrap();
        let (result, server) = tokio::join!(
            probe_profile(target, &protocol, SECOND_PROFILE),
            timeout(ATTEMPT_TIMEOUT, fixture)
        );
        server.unwrap();
        assert_eq!(result.outcome, ProbeOutcome::ProfileOnly);
    }
}

#[tokio::test]
async fn registry_and_optional_death_location_must_be_complete() {
    let mut login = vec![0, 0, 0, 42, 0, 0, 255, 1];
    let level = "minecraft:overworld";
    level.serialize(&mut login).unwrap();
    let registry_start = login.len();
    login.extend_from_slice(b"\x0a\x00\x00\x09\x00\x01l\x0a\x00\x00\x00\x01\x00\x00");
    level.serialize(&mut login).unwrap();
    level.serialize(&mut login).unwrap();
    login.extend_from_slice(&[0; 8]);
    login.extend_from_slice(&[4, 3, 3, 0, 1, 0, 0, 1]);
    level.serialize(&mut login).unwrap();
    login.extend_from_slice(&[0; 8]);

    for (length, outcome, permission_level) in [
        (registry_start + 13, ProbeOutcome::ProfileOnly, None),
        (login.len() - 1, ProbeOutcome::ProfileOnly, None),
        (login.len(), ProbeOutcome::EnteredPlay, Some(3)),
    ] {
        let (listener, target) = listen().await;
        let fixture = async {
            let mut stream = accept_login_for_version(&listener, FIRST_PROFILE, 759).await;
            let mut profile = FIRST_PROFILE.uuid.as_bytes().to_vec();
            FIRST_PROFILE.name.serialize(&mut profile).unwrap();
            profile.push(0);
            send_packet(&mut stream, None, 2, profile).await.unwrap();
            send_join_and_entity_event(&mut stream, None, 0x23, &login[..length], 0x18).await;
        };
        let protocol = Protocol::for_number(759).unwrap();
        let (result, server) = tokio::join!(
            probe_profile(target, &protocol, FIRST_PROFILE),
            timeout(ATTEMPT_TIMEOUT, fixture)
        );
        server.unwrap();
        assert_eq!(result.outcome, outcome);
        assert_eq!(result.permission_level, permission_level);
    }
}

#[tokio::test]
async fn configuration_rejects_a_four_byte_frame_length_before_reading_the_body() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, FIRST_PROFILE).await;
        accept_profile(&mut stream, None, FIRST_PROFILE).await;
        stream.write_all(&[0x80; 3]).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FIRST_PROFILE),
        timeout(Duration::from_secs(2), fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::ProfileOnly);
    assert_eq!(result.permission_level, None);
}

#[tokio::test]
async fn advanced_frames_accept_vanilla_limits_and_reject_oversized_play_inflation() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, FIRST_PROFILE).await;
        let threshold = 1 << 22;
        let compression = Some(threshold);
        let mut payload = Vec::new();
        VarInt(threshold).write_sync(&mut payload).unwrap();
        send_packet(&mut stream, None, 3, payload).await.unwrap();
        accept_profile(&mut stream, compression, FIRST_PROFILE).await;

        let mut at_wire_limit = vec![0; (1 << 21) - 1];
        at_wire_limit[1] = 5;
        RawPacket::new(at_wire_limit)
            .write_async(&mut stream)
            .await
            .unwrap();
        send_packet(&mut stream, compression, 5, vec![0; (1 << 23) - 1])
            .await
            .unwrap();
        finish_configuration(&mut stream, compression).await;

        let mut frames = oversized_compressed_packet((1 << 23) + 1);
        UncompressedPacket::new(0x29, PLAY_LOGIN_1_20_4.to_vec())
            .to_raw_packet_compressed(compression)
            .unwrap()
            .write_sync(&mut frames)
            .unwrap();
        stream.write_all(&frames).await.unwrap();
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FIRST_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::ProfileOnly);
    assert_eq!(result.permission_level, None);
}

#[tokio::test]
async fn legacy_play_rejects_inflation_above_two_mib() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login_for_version(&listener, FIRST_PROFILE, 340).await;
        send_packet(&mut stream, None, 3, vec![0]).await.unwrap();
        let compression = Some(0);
        let mut profile = Vec::new();
        FIRST_PROFILE
            .uuid
            .to_string()
            .serialize(&mut profile)
            .unwrap();
        FIRST_PROFILE.name.serialize(&mut profile).unwrap();
        send_packet(&mut stream, compression, 2, profile)
            .await
            .unwrap();

        let mut frames = oversized_compressed_packet((1 << 21) + 1);
        let login = b"\x00\x00\x00\x2a\x00\x00\x00\x00\x00\x02\x04\x04flat\x00";
        UncompressedPacket::new(0x23, login.to_vec())
            .to_raw_packet_compressed(compression)
            .unwrap()
            .write_sync(&mut frames)
            .unwrap();
        stream.write_all(&frames).await.unwrap();
    };
    let protocol = Protocol::for_number(340).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FIRST_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, ProbeOutcome::ProfileOnly);
    assert_eq!(result.permission_level, None);
}

fn oversized_compressed_packet(size: i32) -> Vec<u8> {
    let mut body = Vec::new();
    VarInt(size).write_sync(&mut body).unwrap();
    body.extend(compress_zlib(&vec![0; usize::try_from(size).unwrap()]).unwrap());
    let mut frame = Vec::new();
    RawPacket::new(body).write_sync(&mut frame).unwrap();
    frame
}
#[tokio::test]
async fn advanced_checks_reuse_worker_address_port_and_exclusion_admission() {
    use crate::engine::tests::{rc, test_engine};

    let (engine, _) = test_engine(rc(false, 0), &["127.0.0.0/8"]);
    let profiles = SYNTHETIC_PROFILES.map(SyntheticProfile::to_wire);
    for (ip, port) in [
        ("127.0.0.1", 25565),
        ("224.0.0.1", 25565),
        ("192.168.1.2", 0),
        ("fixture.invalid", 25565),
    ] {
        assert_eq!(
            check(&engine, ip, port, &profiles, false).await,
            Err(AdvancedProbeFailure::TargetRejected)
        );
    }
}

#[tokio::test]
async fn advanced_logins_remain_sequential_after_a_reset_or_timeout() {
    for [first_profile, second_profile] in [
        [FIRST_PROFILE, SECOND_PROFILE],
        [SECOND_PROFILE, FIRST_PROFILE],
    ] {
        for reset in [true, false] {
            let (listener, target) = listen().await;
            let fixture = async {
                reply_status(&listener, 765).await;

                let mut known = accept_login(&listener, first_profile).await;
                assert!(
                    timeout(Duration::from_millis(100), listener.accept())
                        .await
                        .is_err()
                );
                if reset {
                    known.set_zero_linger().unwrap();
                } else {
                    assert_eq!(known.read(&mut [0]).await.unwrap(), 0);
                }
                drop(known);

                let mut fresh = accept_login(&listener, second_profile).await;
                accept_profile(&mut fresh, None, second_profile).await;
                finish_configuration(&mut fresh, None).await;
                send_join_and_entity_event(&mut fresh, None, 0x29, PLAY_LOGIN_1_20_4, 0x1d).await;
                assert!(
                    timeout(Duration::from_millis(100), listener.accept())
                        .await
                        .is_err()
                );
            };
            let profiles = [first_profile, second_profile];
            let (result, server) = tokio::join!(
                probe_target(target, || true, &profiles),
                timeout(STATUS_TIMEOUT + ATTEMPT_TIMEOUT * 2, fixture)
            );
            server.unwrap();
            let result = result.unwrap();
            let [known, fresh]: [AdvancedProbeAttempt; 2] = result.attempts.try_into().unwrap();
            assert_eq!(known.outcome(), ProbeOutcome::Unavailable);
            assert_eq!(known.permission_level, None);
            assert_eq!(fresh.outcome(), ProbeOutcome::EnteredPlay);
            assert_eq!(fresh.permission_level, Some(3));
        }
    }
}
