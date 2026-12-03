use serde::Deserialize;
use std::{env, fs, path::PathBuf};
use tonic::transport::{Identity, ServerTlsConfig};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub database: Option<DatabaseConfig>,
    pub backend: Option<BackendConfig>,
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
        Ok(toml::from_str(&content)
            .map_err(|e| format!("Failed to parse config file {:?}: {}", path, e))?)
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
    fn rejects_removed_advanced_section() {
        let error = toml::from_str::<Config>("[advanced]").unwrap_err();
        assert!(error.to_string().contains("unknown field `advanced`"));
    }
}
