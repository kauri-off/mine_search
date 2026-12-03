use tokio::sync::broadcast;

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
