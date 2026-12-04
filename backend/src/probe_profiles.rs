use proto::worker::ProbeProfileIdentity;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SyntheticProfile {
    pub name: &'static str,
    pub uuid: Uuid,
}

pub const SYNTHETIC_PROFILES: [SyntheticProfile; 2] = [
    SyntheticProfile {
        name: "MineSearchKnown",
        uuid: Uuid::from_u128(0x1553e2f8_8d66_3c59_9297_b9c9b45c8d06),
    },
    SyntheticProfile {
        name: "MineSearchFresh",
        uuid: Uuid::from_u128(0x31ac7755_b384_3286_84f4_524147335052),
    },
];

impl SyntheticProfile {
    pub fn from_wire(profile: &ProbeProfileIdentity) -> Option<Self> {
        SYNTHETIC_PROFILES.into_iter().find(|approved| {
            profile.nick == approved.name && profile.uuid.as_slice() == approved.uuid.as_bytes()
        })
    }

    pub fn to_wire(self) -> ProbeProfileIdentity {
        ProbeProfileIdentity {
            nick: self.name.to_owned(),
            uuid: self.uuid.as_bytes().to_vec(),
        }
    }
}
