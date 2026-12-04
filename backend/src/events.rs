use tokio::sync::broadcast;

const CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerEvent {
    pub server_id: i32,
    pub kind: ServerEventKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerEventKind {
    Catalog,
    AdvancedPing,
    ProbePermissions,
}

pub struct ServerEvents {
    tx: broadcast::Sender<ServerEvent>,
}

impl Default for ServerEvents {
    fn default() -> Self {
        let (tx, _) = broadcast::channel(CAPACITY);
        Self { tx }
    }
}

impl ServerEvents {
    pub fn notify(&self, server_id: i32) {
        self.send(server_id, ServerEventKind::Catalog);
    }

    pub fn notify_advanced_ping(&self, server_id: i32) {
        self.send(server_id, ServerEventKind::AdvancedPing);
    }

    pub fn notify_probe_permissions(&self, server_id: i32) {
        self.send(server_id, ServerEventKind::ProbePermissions);
    }

    fn send(&self, server_id: i32, kind: ServerEventKind) {
        let _ = self.tx.send(ServerEvent { server_id, kind });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.tx.subscribe()
    }
}
