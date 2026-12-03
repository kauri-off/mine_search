use mc_protocol::ser::{Serialize, deserialize_string_with_max};
use tokio::{io::AsyncReadExt, net::TcpListener};

use super::*;

async fn read_packet(stream: &mut TcpStream, threshold: Option<i32>, id: i32) -> Vec<u8> {
    let packet = read_advanced_packet(stream, threshold).await.unwrap();
    assert_eq!(packet.packet_id, id);
    packet.payload
}

async fn accept_login(listener: &TcpListener, profile: SyntheticProfile) -> TcpStream {
    let (mut stream, _) = listener.accept().await.unwrap();
    let handshake = read_packet(&mut stream, None, 0).await;
    let mut payload = handshake.as_slice();
    assert_eq!(VarInt::read_sync(&mut payload).unwrap().0, 765);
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
    assert_eq!(payload, profile.uuid.as_bytes());
    stream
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

#[tokio::test]
async fn only_the_joined_entity_supplies_a_permission_level() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, KNOWN_PROFILE).await;
        send_packet(&mut stream, None, 3, vec![0]).await.unwrap();
        let compression = Some(0);
        accept_profile(&mut stream, compression, KNOWN_PROFILE).await;

        send_packet(&mut stream, compression, 2, vec![])
            .await
            .unwrap();
        assert!(read_packet(&mut stream, compression, 2).await.is_empty());

        send_packet(&mut stream, compression, 0x1d, vec![0, 0, 0, 42, 28])
            .await
            .unwrap();
        let play_login = b"\x00\x00\x00\x2a\x00\x01\x13minecraft:overworld\x04\x03\x03\x00\x01\x00\x13minecraft:overworld\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x00\x00\xff\x00\x00\x00\x00";
        send_packet(&mut stream, compression, 0x29, play_login.to_vec())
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
        probe_profile(target, &protocol, KNOWN_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, LocalProbeOutcome::EnteredPlay);
    assert_eq!(result.permission_level, Some(0));
}

#[tokio::test]
async fn profile_and_configuration_without_play_provide_no_join_evidence() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, KNOWN_PROFILE).await;
        accept_profile(&mut stream, None, KNOWN_PROFILE).await;
        send_packet(&mut stream, None, 2, vec![]).await.unwrap();
        assert!(read_packet(&mut stream, None, 2).await.is_empty());
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, KNOWN_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, LocalProbeOutcome::ProfileOnly);
    assert_eq!(result.permission_level, None);
}

#[tokio::test]
async fn unsupported_configuration_ends_without_play() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, FRESH_PROFILE).await;
        accept_profile(&mut stream, None, FRESH_PROFILE).await;
        send_packet(&mut stream, None, 0x7f, vec![]).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FRESH_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, LocalProbeOutcome::Unsupported);
    assert_eq!(result.permission_level, None);
}

#[tokio::test]
async fn encryption_request_ends_without_a_response() {
    let (listener, target) = listen().await;
    let fixture = async {
        let mut stream = accept_login(&listener, FRESH_PROFILE).await;
        let request = vec![0, 3, 1, 2, 3, 4, 1, 2, 3, 4];
        send_packet(&mut stream, None, 1, request).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    };
    let protocol = Protocol::for_number(765).unwrap();
    let (result, server) = tokio::join!(
        probe_profile(target, &protocol, FRESH_PROFILE),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    assert_eq!(result.outcome, LocalProbeOutcome::AuthenticationRequired);
    assert_eq!(result.permission_level, None);
}

#[test]
fn encrypted_login_without_authentication_is_unsupported() {
    let mut request = vec![0, 3, 1, 2, 3, 4, 1, 2, 3, 4, 0];
    assert_eq!(
        encryption_outcome(766, &request).unwrap(),
        LocalProbeOutcome::Unsupported
    );
    *request.last_mut().unwrap() = 1;
    assert_eq!(
        encryption_outcome(766, &request).unwrap(),
        LocalProbeOutcome::AuthenticationRequired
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
    let fixture = async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_packet(&mut stream, None, 0).await;
        assert!(read_packet(&mut stream, None, 0).await.is_empty());
        let mut status = Vec::new();
        r#"{"version":{"name":"Fixture","protocol":99999}}"#
            .serialize(&mut status)
            .unwrap();
        send_packet(&mut stream, None, 0, status).await.unwrap();
        let ping = read_packet(&mut stream, None, 1).await;
        assert_eq!(ping.len(), 8);
        send_packet(&mut stream, None, 1, ping).await.unwrap();
    };
    let (result, server) = tokio::join!(
        probe_local(target.port()),
        timeout(ATTEMPT_TIMEOUT, fixture)
    );
    server.unwrap();
    let result = result.unwrap();
    assert_eq!(result.version, "Fixture");
    assert_eq!(result.protocol, 99999);
    for attempt in [result.known_profile, result.fresh_profile] {
        assert_eq!(attempt.outcome, LocalProbeOutcome::Unsupported);
        assert_eq!(attempt.permission_level, None);
    }
}
