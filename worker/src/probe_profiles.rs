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
        MinecraftProfile {
            name: "MineSearchKnown".into(),
            uuid: Uuid::from_u128(0x1553e2f8_8d66_3c59_9297_b9c9b45c8d06),
        },
        MinecraftProfile {
            name: "MineSearchFresh".into(),
            uuid: Uuid::from_u128(0x31ac7755_b384_3286_84f4_524147335052),
        },
    ]
});

pub fn find_synthetic_profile(profile: &ProbeProfileIdentity) -> Option<&'static MinecraftProfile> {
    SYNTHETIC_PROFILES.iter().find(|approved| {
        profile.nick == approved.name && profile.uuid.as_slice() == approved.uuid.as_bytes()
    })
}

impl MinecraftProfile {
    pub fn to_wire(&self) -> ProbeProfileIdentity {
        ProbeProfileIdentity {
            nick: self.name.clone(),
            uuid: self.uuid.as_bytes().to_vec(),
        }
    }
}
