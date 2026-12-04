use std::io::Read;

use anyhow::ensure;
use mc_protocol::{
    ser::{Deserialize, deserialize_string_with_max},
    varint::VarInt,
};
use uuid::Uuid;

use super::{MinecraftProfile, play_login::PlayLogin};

pub(super) struct Protocol {
    pub number: i32,
    pub profile: ProfileFormat,
    pub compression: bool,
    pub configuration: Option<Configuration>,
    pub play: PlayPackets,
}

#[derive(Clone, Copy)]
pub(super) struct PlayPackets {
    pub join: i32,
    pub login: PlayLogin,
    pub disconnect: i32,
    pub entity_event: Option<i32>,
    pub reconfigure: Option<i32>,
}

#[derive(Clone, Copy)]
pub(super) enum Configuration {
    V1_20_2,
    V1_20_4,
    V1_20_6,
    V1_21_1,
    V1_21_11,
}

pub(super) enum ConfigurationAction {
    Finish(i32),
    KeepAlive(i32),
    Ping(i32),
    SelectKnownPacks(i32),
    Skip,
    Disconnect,
    Unsupported,
}

pub(super) enum ProfileFormat {
    TextUuid,
    BinaryUuid,
    Properties,
    StrictErrorFlag,
    SessionId,
}

impl Protocol {
    pub fn for_number(number: i32) -> Option<Self> {
        use self::{Configuration as Config, ProfileFormat::*};

        let (profile, configuration, play) = match number {
            4 => (
                TextUuid,
                None,
                PlayPackets {
                    join: 0x01,
                    login: PlayLogin::V1_7,
                    disconnect: 0x40,
                    entity_event: None,
                    reconfigure: None,
                },
            ),
            5 => (
                TextUuid,
                None,
                PlayPackets {
                    join: 0x01,
                    login: PlayLogin::V1_7,
                    disconnect: 0x40,
                    entity_event: None,
                    reconfigure: None,
                },
            ),
            340 => (
                TextUuid,
                None,
                PlayPackets {
                    join: 0x23,
                    login: PlayLogin::V1_12,
                    disconnect: 0x1a,
                    entity_event: Some(0x1b),
                    reconfigure: None,
                },
            ),
            393 => (
                TextUuid,
                None,
                PlayPackets {
                    join: 0x25,
                    login: PlayLogin::V1_12,
                    disconnect: 0x1b,
                    entity_event: Some(0x1c),
                    reconfigure: None,
                },
            ),
            578 => (
                TextUuid,
                None,
                PlayPackets {
                    join: 0x26,
                    login: PlayLogin::V1_15,
                    disconnect: 0x1b,
                    entity_event: Some(0x1c),
                    reconfigure: None,
                },
            ),
            735 => (
                BinaryUuid,
                None,
                PlayPackets {
                    join: 0x25,
                    login: PlayLogin::V1_16,
                    disconnect: 0x1a,
                    entity_event: Some(0x1b),
                    reconfigure: None,
                },
            ),
            754 => (
                BinaryUuid,
                None,
                PlayPackets {
                    join: 0x24,
                    login: PlayLogin::V1_16_5,
                    disconnect: 0x19,
                    entity_event: Some(0x1a),
                    reconfigure: None,
                },
            ),
            758 => (
                BinaryUuid,
                None,
                PlayPackets {
                    join: 0x26,
                    login: PlayLogin::V1_18_2,
                    disconnect: 0x1a,
                    entity_event: Some(0x1b),
                    reconfigure: None,
                },
            ),
            759 => (
                Properties,
                None,
                PlayPackets {
                    join: 0x23,
                    login: PlayLogin::V1_19,
                    disconnect: 0x17,
                    entity_event: Some(0x18),
                    reconfigure: None,
                },
            ),
            760 => (
                Properties,
                None,
                PlayPackets {
                    join: 0x25,
                    login: PlayLogin::V1_19,
                    disconnect: 0x19,
                    entity_event: Some(0x1a),
                    reconfigure: None,
                },
            ),
            763 => (
                Properties,
                None,
                PlayPackets {
                    join: 0x28,
                    login: PlayLogin::V1_20_1,
                    disconnect: 0x1a,
                    entity_event: Some(0x1c),
                    reconfigure: None,
                },
            ),
            764 => (
                Properties,
                Some(Config::V1_20_2),
                PlayPackets {
                    join: 0x29,
                    login: PlayLogin::V1_20_2,
                    disconnect: 0x1b,
                    entity_event: Some(0x1d),
                    reconfigure: Some(0x65),
                },
            ),
            765 => (
                Properties,
                Some(Config::V1_20_4),
                PlayPackets {
                    join: 0x29,
                    login: PlayLogin::V1_20_2,
                    disconnect: 0x1b,
                    entity_event: Some(0x1d),
                    reconfigure: Some(0x67),
                },
            ),
            766 => (
                StrictErrorFlag,
                Some(Config::V1_20_6),
                PlayPackets {
                    join: 0x2b,
                    login: PlayLogin::V1_20_6,
                    disconnect: 0x1d,
                    entity_event: Some(0x1f),
                    reconfigure: Some(0x69),
                },
            ),
            767 => (
                StrictErrorFlag,
                Some(Config::V1_21_1),
                PlayPackets {
                    join: 0x2b,
                    login: PlayLogin::V1_20_6,
                    disconnect: 0x1d,
                    entity_event: Some(0x1f),
                    reconfigure: Some(0x69),
                },
            ),
            768 => (
                Properties,
                Some(Config::V1_21_1),
                PlayPackets {
                    join: 0x2c,
                    login: PlayLogin::V1_21_3,
                    disconnect: 0x1d,
                    entity_event: Some(0x1f),
                    reconfigure: Some(0x70),
                },
            ),
            774 => (
                Properties,
                Some(Config::V1_21_11),
                PlayPackets {
                    join: 0x30,
                    login: PlayLogin::V1_21_3,
                    disconnect: 0x20,
                    entity_event: Some(0x22),
                    reconfigure: Some(0x74),
                },
            ),
            775 => (
                Properties,
                Some(Config::V1_21_11),
                PlayPackets {
                    join: 0x31,
                    login: PlayLogin::V26_1_2,
                    disconnect: 0x20,
                    entity_event: Some(0x22),
                    reconfigure: Some(0x76),
                },
            ),
            776 => (
                SessionId,
                Some(Config::V1_21_11),
                PlayPackets {
                    join: 0x31,
                    login: PlayLogin::V26_2,
                    disconnect: 0x20,
                    entity_event: Some(0x22),
                    reconfigure: Some(0x76),
                },
            ),
            _ => return None,
        };
        Some(Self {
            number,
            profile,
            configuration,
            play,
            compression: number >= 340,
        })
    }
}

impl Configuration {
    pub fn action(self, packet: i32) -> ConfigurationAction {
        use ConfigurationAction::*;

        match self {
            Self::V1_20_2 => match packet {
                0x00 | 0x05 | 0x07 | 0x08 => Skip,
                0x01 => Disconnect,
                0x02 => Finish(0x02),
                0x03 => KeepAlive(0x03),
                0x04 => Ping(0x04),
                _ => Unsupported,
            },
            Self::V1_20_4 => match packet {
                0x00 | 0x05 | 0x06 | 0x08 | 0x09 => Skip,
                0x01 => Disconnect,
                0x02 => Finish(0x02),
                0x03 => KeepAlive(0x03),
                0x04 => Ping(0x04),
                _ => Unsupported,
            },
            Self::V1_20_6 => match packet {
                0x01 | 0x06 | 0x07 | 0x08 | 0x0c | 0x0d => Skip,
                0x02 => Disconnect,
                0x03 => Finish(0x03),
                0x04 => KeepAlive(0x04),
                0x05 => Ping(0x05),
                0x0e => SelectKnownPacks(0x07),
                _ => Unsupported,
            },
            Self::V1_21_1 => match packet {
                0x01 | 0x06 | 0x07 | 0x08 | 0x0c | 0x0d | 0x0f | 0x10 => Skip,
                0x02 => Disconnect,
                0x03 => Finish(0x03),
                0x04 => KeepAlive(0x04),
                0x05 => Ping(0x05),
                0x0e => SelectKnownPacks(0x07),
                _ => Unsupported,
            },
            Self::V1_21_11 => match packet {
                0x01 | 0x06 | 0x07 | 0x08 | 0x0c | 0x0d | 0x0f | 0x10 | 0x11 => Skip,
                0x02 => Disconnect,
                0x03 => Finish(0x03),
                0x04 => KeepAlive(0x04),
                0x05 => Ping(0x05),
                0x0e => SelectKnownPacks(0x07),
                _ => Unsupported,
            },
        }
    }
}

impl ProfileFormat {
    pub fn matches(&self, mut payload: &[u8], profile: &MinecraftProfile) -> anyhow::Result<bool> {
        let uuid = match self {
            Self::TextUuid => Uuid::parse_str(&deserialize_string_with_max(&mut payload, 36)?)?,
            _ => Uuid::deserialize(&mut payload)?,
        };
        let name = deserialize_string_with_max(&mut payload, 16)?;

        if matches!(
            self,
            Self::Properties | Self::StrictErrorFlag | Self::SessionId
        ) {
            let properties = VarInt::read_sync(&mut payload)?.0;
            ensure!(
                (0..=16).contains(&properties),
                "invalid profile property count"
            );
            for _ in 0..properties {
                let _ = deserialize_string_with_max(&mut payload, 64)?;
                let _ = deserialize_string_with_max(&mut payload, 32767)?;
                let mut signed = [0];
                payload.read_exact(&mut signed)?;
                match signed[0] {
                    0 => {}
                    1 => {
                        let _ = deserialize_string_with_max(&mut payload, 1024)?;
                    }
                    _ => anyhow::bail!("invalid profile signature flag"),
                }
            }
        }

        match self {
            Self::StrictErrorFlag => {
                let mut flag = [0];
                payload.read_exact(&mut flag)?;
                ensure!(flag[0] <= 1, "invalid strict error handling flag");
            }
            Self::SessionId => {
                let _ = Uuid::deserialize(&mut payload)?;
            }
            _ => {}
        }

        ensure!(payload.is_empty(), "unexpected bytes after profile");
        Ok(name == profile.name && uuid == profile.uuid)
    }
}
