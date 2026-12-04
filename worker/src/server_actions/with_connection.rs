use std::time::Duration;

use anyhow::{anyhow, bail};
use mc_protocol::prelude::*;
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use uuid::Uuid;
use worker::probe_profiles::MinecraftProfile;

use crate::packets::*;

pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub struct ExtraData {
    pub is_online_mode: bool,
    pub disconnect_reason: Option<Value>,
}

pub async fn get_extra_data(ip: String, port: u16, protocol: i32) -> anyhow::Result<ExtraData> {
    timeout(LOGIN_TIMEOUT, async move {
        let mut conn = TcpStream::connect(&format!("{}:{}", ip, port)).await?;
        login_exchange(&mut conn, ip, port, protocol).await
    })
    .await
    .map_err(|_| anyhow!("login probe timed out"))?
}

async fn login_exchange<S: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut S,
    ip: String,
    port: u16,
    protocol: i32,
) -> anyhow::Result<ExtraData> {
    let handshake = c2s::Handshake {
        protocol_version: VarInt(protocol),
        server_address: ip,
        server_port: port,
        intent: VarInt(2),
    };

    UncompressedPacket::from_packet(&handshake)?
        .write_async(conn)
        .await?;

    let profile = MinecraftProfile {
        name: "Notch".to_string(),
        uuid: Uuid::from_u128(0x069a79f444e94726a5befca90e38aaf5),
    };

    c2s::LoginStart { profile: &profile }
        .raw_by_protocol(protocol)?
        .write_async(conn)
        .await?;

    let mut threshold = None;

    loop {
        let frame = read_frame(conn).await?;
        let packet = decode_frame(&frame, threshold)?;

        match packet.packet_id {
            s2c::LoginDisconnect::PACKET_ID => {
                let reason: String = packet.deserialize_payload::<s2c::LoginDisconnect>()?.reason;
                return Ok(ExtraData {
                    is_online_mode: false,
                    disconnect_reason: Some(parse_reason(reason)),
                });
            }
            s2c::EncryptionRequest::PACKET_ID => {
                return Ok(ExtraData {
                    is_online_mode: true,
                    disconnect_reason: None,
                });
            }
            s2c::LoginFinished::PACKET_ID => {
                return Ok(ExtraData {
                    is_online_mode: false,
                    disconnect_reason: None,
                });
            }
            s2c::SetCompression::PACKET_ID if threshold.is_none() => {
                threshold = Some(
                    packet
                        .deserialize_payload::<s2c::SetCompression>()?
                        .threshold
                        .0,
                );
            }
            other => bail!("unexpected login packet 0x{other:02x}"),
        }
    }
}

fn parse_reason(reason: String) -> Value {
    serde_json::from_str(&reason).unwrap_or(Value::String(reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, DuplexStream, duplex};

    fn string_payload(s: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        s.to_string().serialize(&mut payload).unwrap();
        payload
    }

    fn varint_payload(v: i32) -> Vec<u8> {
        let mut payload = Vec::new();
        VarInt(v).write_sync(&mut payload).unwrap();
        payload
    }

    async fn server_with(packets: Vec<(i32, Vec<u8>)>) -> (DuplexStream, DuplexStream) {
        let (client, mut server) = duplex(1 << 20);
        for (id, payload) in packets {
            UncompressedPacket::new(id, payload)
                .write_async(&mut server)
                .await
                .unwrap();
        }
        (client, server)
    }

    async fn run(client: &mut DuplexStream) -> anyhow::Result<ExtraData> {
        login_exchange(client, "8.8.8.8".into(), 25565, 765).await
    }

    #[tokio::test]
    async fn encryption_request_means_online_mode() {
        let (mut client, _server) = server_with(vec![(0x01, vec![])]).await;
        assert!(run(&mut client).await.unwrap().is_online_mode);
    }

    #[tokio::test]
    async fn login_success_means_offline_mode() {
        let (mut client, _server) = server_with(vec![(0x02, vec![])]).await;
        let extra = run(&mut client).await.unwrap();
        assert!(!extra.is_online_mode);
        assert!(extra.disconnect_reason.is_none());
    }

    #[tokio::test]
    async fn json_disconnect_reason_is_parsed() {
        let (mut client, _server) =
            server_with(vec![(0x00, string_payload(r#"{"text":"whitelisted"}"#))]).await;
        let extra = run(&mut client).await.unwrap();
        assert_eq!(extra.disconnect_reason.unwrap()["text"], "whitelisted");
    }

    #[tokio::test]
    async fn plain_text_disconnect_reason_is_kept() {
        let (mut client, _server) = server_with(vec![(0x00, string_payload("go away"))]).await;
        let extra = run(&mut client).await.unwrap();
        assert_eq!(extra.disconnect_reason.unwrap(), Value::from("go away"));
    }

    #[tokio::test]
    async fn compressed_packets_after_set_compression_are_read() {
        let (mut client, mut server) = server_with(vec![(0x03, varint_payload(1))]).await;
        UncompressedPacket::new(0x01, vec![0u8; 64])
            .to_raw_packet_compressed(Some(1))
            .unwrap()
            .write_async(&mut server)
            .await
            .unwrap();
        assert!(run(&mut client).await.unwrap().is_online_mode);
    }

    #[tokio::test]
    async fn compressed_disconnect_below_threshold_preserves_reason() {
        let (mut client, mut server) = server_with(vec![(0x03, varint_payload(256))]).await;
        UncompressedPacket::new(0x00, string_payload(r#"{"text":"whitelisted"}"#))
            .to_raw_packet_compressed(Some(0))
            .unwrap()
            .write_async(&mut server)
            .await
            .unwrap();
        let extra = run(&mut client).await.unwrap();
        assert_eq!(extra.disconnect_reason.unwrap()["text"], "whitelisted");
    }

    #[tokio::test]
    async fn negative_threshold_disables_compression() {
        let (mut client, _server) =
            server_with(vec![(0x03, varint_payload(-1)), (0x01, vec![])]).await;
        assert!(run(&mut client).await.unwrap().is_online_mode);
    }

    #[tokio::test]
    async fn repeated_set_compression_is_rejected() {
        let (mut client, mut server) = server_with(vec![(0x03, varint_payload(-1))]).await;
        UncompressedPacket::new(0x03, varint_payload(-1))
            .write_async(&mut server)
            .await
            .unwrap();
        assert!(run(&mut client).await.is_err());
    }

    #[tokio::test]
    async fn compressed_data_length_over_cap_is_rejected() {
        let (mut client, mut server) = server_with(vec![(0x03, varint_payload(1))]).await;
        let mut frame = Vec::new();
        VarInt(MAX_FRAME_LEN as i32 + 1)
            .write_sync(&mut frame)
            .unwrap();
        frame.extend_from_slice(&[0u8; 8]);
        RawPacket::new(frame)
            .write_async(&mut server)
            .await
            .unwrap();
        assert!(run(&mut client).await.is_err());
    }

    #[tokio::test]
    async fn unknown_packet_is_an_error() {
        let (mut client, _server) = server_with(vec![(0x04, vec![])]).await;
        let err = run(&mut client).await.unwrap_err();
        assert!(err.to_string().contains("0x04"));
    }

    #[tokio::test]
    async fn eof_mid_frame_is_an_error() {
        let (mut client, mut server) = duplex(1 << 16);
        server.write_all(&[0x05, 0x00]).await.unwrap();
        drop(server);
        assert!(run(&mut client).await.is_err());
    }
}
