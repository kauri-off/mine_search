use std::sync::Arc;

use crate::{database::DatabaseWrapper, events::ServerEvents, registry::WorkerRegistry};

pub struct WatchtowerConfig {
    pub url: String,
    pub token: String,
}

pub struct AppState {
    pub db: Arc<DatabaseWrapper>,
    pub registry: Arc<WorkerRegistry>,
    pub events: Arc<ServerEvents>,
    pub watchtower: Option<WatchtowerConfig>,
}
