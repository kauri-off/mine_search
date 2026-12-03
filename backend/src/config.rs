use serde::Deserialize;
use std::{collections::BTreeSet, env, fs, net::SocketAddrV4, path::PathBuf};
use tonic::transport::{Identity, ServerTlsConfig};

#[derive(Debug, Deserialize)]
pub struct Config {
    pub database: Option<DatabaseConfig>,
    pub backend: Option<BackendConfig>,
    #[serde(default)]
    pub advanced: AdvancedConfig,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdvancedConfig {
    #[serde(default)]
    pub allowed_targets: BTreeSet<SocketAddrV4>,
}

impl AdvancedConfig {
    fn validate(&self) -> Result<(), &'static str> {
        if self.allowed_targets.iter().any(|target| {
            target.port() == 0
                || target.ip().is_unspecified()
                || target.ip().is_broadcast()
                || target.ip().is_multicast()
        }) {
            return Err(
                "[advanced].allowed_targets must contain IPv4 unicast addresses with nonzero ports",
            );
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub struct DatabaseConfig {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct BackendConfig {
    pub password: String,
    pub jwt_secret: Option<String>,
    pub grpc_addr: Option<String>,
    pub worker_token: Option<String>,
    pub allow_insecure_workers: Option<bool>,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
}

impl BackendConfig {
    pub fn grpc_addr(&self) -> String {
        self.grpc_addr
            .clone()
            .unwrap_or_else(|| "0.0.0.0:3000".to_string())
    }

    pub fn tls_config(&self) -> Result<Option<ServerTlsConfig>, Box<dyn std::error::Error>> {
        let (cert_path, key_path) = match (&self.tls_cert, &self.tls_key) {
            (None, None) => return Ok(None),
            (Some(cert_path), Some(key_path)) => (cert_path, key_path),
            (Some(_), None) => {
                return Err("[backend].tls_key is required when [backend].tls_cert is set".into());
            }
            (None, Some(_)) => {
                return Err("[backend].tls_cert is required when [backend].tls_key is set".into());
            }
        };
        let cert = fs::read(cert_path)
            .map_err(|e| format!("Failed to read [backend].tls_cert {cert_path:?}: {e}"))?;
        let key = fs::read(key_path)
            .map_err(|e| format!("Failed to read [backend].tls_key {key_path:?}: {e}"))?;
        Ok(Some(
            ServerTlsConfig::new().identity(Identity::from_pem(cert, key)),
        ))
    }
}

impl Config {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = config_path();
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read config file {:?}: {}", path, e))?;
        let config: Self = toml::from_str(&content)
            .map_err(|e| format!("Failed to parse config file {:?}: {}", path, e))?;
        config.advanced.validate()?;
        Ok(config)
    }
}

fn config_path() -> PathBuf {
    let args: Vec<String> = env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--config")
        && let Some(val) = args.get(pos + 1)
    {
        return PathBuf::from(val);
    }
    if let Ok(val) = env::var("CONFIG_PATH") {
        return PathBuf::from(val);
    }
    PathBuf::from("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_config_is_opt_in_and_requires_literal_ipv4_targets() {
        let config: Config = toml::from_str("").unwrap();
        assert!(config.advanced.allowed_targets.is_empty());

        let config: Config = toml::from_str(
            r#"[advanced]
               allowed_targets = ["127.0.0.1:25565", "127.0.0.2:25566", "127.0.0.1:25565"]"#,
        )
        .unwrap();
        assert!(config.advanced.validate().is_ok());
        assert_eq!(config.advanced.allowed_targets.len(), 2);

        for address in ["localhost:25565", "[::1]:25565", "127.0.0.1"] {
            let input = format!("[advanced]\nallowed_targets = [\"{address}\"]");
            assert!(toml::from_str::<Config>(&input).is_err());
        }
        let config: Config = toml::from_str(
            r#"[advanced]
               allowed_targets = ["127.0.0.1:0"]"#,
        )
        .unwrap();
        assert!(config.advanced.validate().is_err());
    }
}
