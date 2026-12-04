use std::sync::LazyLock;

use proto::worker::ProbeProfileIdentity;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub struct MinecraftProfile {
    pub name: String,
    pub uuid: Uuid,
}

pub static SYNTHETIC_PROFILES: LazyLock<[MinecraftProfile; 2]> = LazyLock::new(|| {
    [
        MinecraftProfile::new(
            "MineSearchKnown",
            Uuid::from_u128(0x1553e2f8_8d66_3c59_9297_b9c9b45c8d06),
        ),
        MinecraftProfile::new(
            "MineSearchFresh",
            Uuid::from_u128(0x31ac7755_b384_3286_84f4_524147335052),
        ),
    ]
});

pub fn find_synthetic_profile(profile: &MinecraftProfile) -> Option<&'static MinecraftProfile> {
    SYNTHETIC_PROFILES
        .iter()
        .find(|&approved| approved == profile)
}

impl MinecraftProfile {
    pub fn new(name: impl Into<String>, uuid: Uuid) -> Self {
        Self {
            name: name.into(),
            uuid,
        }
    }

    pub fn from_uuid_str(name: impl Into<String>, uuid: &str) -> Result<Self, uuid::Error> {
        Ok(Self::new(name, Uuid::parse_str(uuid)?))
    }

    pub fn from_uuid_bytes(name: impl Into<String>, uuid: &[u8]) -> Result<Self, uuid::Error> {
        Ok(Self::new(name, Uuid::from_slice(uuid)?))
    }

    pub fn uuid_bytes(&self) -> &[u8; 16] {
        self.uuid.as_bytes()
    }

    pub fn uuid_string(&self) -> String {
        self.uuid.hyphenated().to_string()
    }

    pub fn from_wire(profile: &ProbeProfileIdentity) -> Result<Self, uuid::Error> {
        Self::from_uuid_bytes(&profile.nick, &profile.uuid)
    }

    pub fn to_wire(&self) -> ProbeProfileIdentity {
        ProbeProfileIdentity {
            nick: self.name.clone(),
            uuid: self.uuid_bytes().to_vec(),
        }
    }
}
