use md5::{Digest, Md5};
use proto::worker::ProbeProfileIdentity;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinecraftProfile {
    pub name: String,
    pub uuid: Uuid,
}

impl MinecraftProfile {
    pub fn new(name: impl Into<String>, uuid: Uuid) -> Self {
        Self {
            name: name.into(),
            uuid,
        }
    }

    pub fn from_offline_name(name: impl Into<String>) -> Self {
        let name = name.into();
        let digest = Md5::digest(format!("OfflinePlayer:{name}"));
        let uuid = uuid::Builder::from_md5_bytes(digest.into()).into_uuid();
        Self::new(name, uuid)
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
