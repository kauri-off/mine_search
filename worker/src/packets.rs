use anyhow::{Context, anyhow, bail};
use mc_protocol::{
    Packet,
    packet::{RawPacket, UncompressedPacket},
    varint::VarInt,
};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const MAX_FRAME_LEN: usize = 128 * 1024;

pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> anyhow::Result<RawPacket> {
    let declared = VarInt::read_async(reader)
        .await
        .context("reading frame length")?
        .0;
    read_frame_body(reader, declared, MAX_FRAME_LEN).await
}

pub(crate) async fn read_frame_body<R: AsyncRead + Unpin>(
    reader: &mut R,
    declared: i32,
    max_len: usize,
) -> anyhow::Result<RawPacket> {
    let len = checked_len(declared, max_len)?;
    if len == 0 {
        bail!("empty frame");
    }
    let mut data = vec![0u8; len];
    reader
        .read_exact(&mut data)
        .await
        .context("reading frame body")?;
    Ok(RawPacket::new(data))
}

pub fn decode_frame(raw: &RawPacket, threshold: Option<i32>) -> anyhow::Result<UncompressedPacket> {
    let threshold = threshold.filter(|t| *t >= 0);
    if threshold.is_some() {
        let mut cursor = std::io::Cursor::new(&raw.data);
        checked_len(
            VarInt::read_sync(&mut cursor)
                .context("reading data length")?
                .0,
            MAX_FRAME_LEN,
        )?;
    }
    Ok(raw.uncompress(threshold.map(|_| 0))?)
}

fn checked_len(declared: i32, max_len: usize) -> anyhow::Result<usize> {
    usize::try_from(declared)
        .ok()
        .filter(|len| *len <= max_len)
        .ok_or_else(|| anyhow!("invalid frame length {declared}"))
}

pub mod c2s {
    use mc_protocol::packet::{PacketError, RawPacket, UncompressedPacket};
    use uuid::Uuid;

    use super::*;

    #[derive(Packet, Debug)]
    #[packet(0x00)]
    pub struct Handshake {
        pub protocol_version: VarInt,
        pub server_address: String,
        pub server_port: u16,
        pub intent: VarInt,
    }

    #[derive(Packet)]
    #[packet(0x00)]
    pub struct StatusRequest {}

    #[derive(Packet)]
    #[packet(0x01)]
    pub struct PingRequest {
        pub timestamp: i64,
    }

    #[derive(Packet, Debug)]
    #[packet(0x00)]
    pub struct LoginStart {
        pub name: String,
        pub uuid: Uuid,
    }

    impl LoginStart {
        // See docs/adr/0008-minecraft-probe-compatibility.md#frame-limits-and-login-compatibility
        pub fn raw_by_protocol(&self, protocol: i32) -> Result<RawPacket, PacketError> {
            if protocol >= 764 {
                UncompressedPacket::from_packet(self)?.to_raw_packet()
            } else if protocol >= 761 {
                let mut payload = Vec::new();
                mc_protocol::ser::Serialize::serialize(&self.name, &mut payload)?;
                mc_protocol::ser::Serialize::serialize(&Some(self.uuid), &mut payload)?;

                mc_protocol::packet::UncompressedPacket {
                    packet_id: Self::PACKET_ID,
                    payload,
                }
                .to_raw_packet()
            } else if protocol == 760 {
                let mut payload = Vec::new();
                mc_protocol::ser::Serialize::serialize(&self.name, &mut payload)?;
                mc_protocol::ser::Serialize::serialize(&false, &mut payload)?;
                mc_protocol::ser::Serialize::serialize(&Some(self.uuid), &mut payload)?;

                mc_protocol::packet::UncompressedPacket {
                    packet_id: Self::PACKET_ID,
                    payload,
                }
                .to_raw_packet()
            } else if protocol == 759 {
                let mut payload = Vec::new();
                mc_protocol::ser::Serialize::serialize(&self.name, &mut payload)?;
                mc_protocol::ser::Serialize::serialize(&false, &mut payload)?;

                mc_protocol::packet::UncompressedPacket {
                    packet_id: Self::PACKET_ID,
                    payload,
                }
                .to_raw_packet()
            } else {
                let mut payload = Vec::new();
                mc_protocol::ser::Serialize::serialize(&self.name, &mut payload)?;

                mc_protocol::packet::UncompressedPacket {
                    packet_id: Self::PACKET_ID,
                    payload,
                }
                .to_raw_packet()
            }
        }
    }
}

pub mod s2c {
    use super::*;

    #[derive(Packet)]
    #[packet(0x00)]
    pub struct StatusResponse {
        pub response: String,
    }

    #[derive(Packet)]
    #[packet(0x01)]
    pub struct PongResponse {
        pub timestamp: i64,
    }

    #[derive(Packet, Debug)]
    #[packet(0x00)]
    pub struct LoginDisconnect {
        pub reason: String,
    }

    #[derive(Packet, Debug)]
    #[packet(0x01)]
    pub struct EncryptionRequest {}

    #[derive(Packet, Debug)]
    #[packet(0x02)]
    pub struct LoginFinished {}

    #[derive(Packet, Debug)]
    #[packet(0x03)]
    pub struct SetCompression {
        pub threshold: VarInt,
    }
}
