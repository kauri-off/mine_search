use serde::Deserialize;
use std::{env, fs, path::PathBuf};

#[derive(Debug, Deserialize)]
pub struct Config {
    pub database: Option<DatabaseConfig>,
    pub backend: Option<BackendConfig>,
}

#[derive(Debug, Deserialize)]
pub struct DatabaseConfig {
    pub url: String,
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
    pub watchtower_url: Option<String>,
    pub watchtower_token: Option<String>,
}

impl BackendConfig {
    pub fn grpc_addr(&self) -> String {
        self.grpc_addr
            .clone()
            .unwrap_or_else(|| "0.0.0.0:3000".to_string())
    }
}

impl Config {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = config_path();
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read config file {:?}: {}", path, e))?;
        let config: Self = toml::from_str(&content)
            .map_err(|e| format!("Failed to parse config file {:?}: {}", path, e))?;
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
