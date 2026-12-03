use std::sync::Arc;

use crate::{
    config::AdvancedConfig, database::DatabaseWrapper, events::ServerEvents,
    registry::WorkerRegistry,
};

pub struct AppState {
    pub db: Arc<DatabaseWrapper>,
    pub registry: Arc<WorkerRegistry>,
    pub events: Arc<ServerEvents>,
    pub advanced: AdvancedState,
}

#[derive(Default)]
pub struct AdvancedState {
    pub config: AdvancedConfig,
    pub run_lock: tokio::sync::Mutex<()>,
}
