use tokio::sync::broadcast;

// See docs/adr/0003-catalog-api-contract.md#live-server-detail
const CAPACITY: usize = 256;

pub struct ServerEvents {
    tx: broadcast::Sender<i32>,
}

impl Default for ServerEvents {
    fn default() -> Self {
        let (tx, _) = broadcast::channel(CAPACITY);
        Self { tx }
    }
}

impl ServerEvents {
    pub fn notify(&self, server_id: i32) {
        let _ = self.tx.send(server_id);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<i32> {
        self.tx.subscribe()
    }
}
