use std::{collections::HashMap, sync::Arc, time::Duration};

use chrono::Utc;
use proto::{
    api::{WorkerInfo, WorkerList},
    worker::{
        PingTask, ScanTask, ServerCommand, SetName, WorkerConfig, WorkerMetrics, server_command,
    },
};
use tokio::sync::{Mutex, RwLock, mpsc};
use tonic::Status;

const SEND_TIMEOUT: Duration = Duration::from_secs(10);

pub type CommandSender = mpsc::Sender<Result<ServerCommand, Status>>;
type NameOverride = Arc<Mutex<Option<SetName>>>;

pub struct WorkerHandle {
    pub name: Option<String>,
    pub online: bool,
    pub last_seen: i64,
    pub config: WorkerConfig,
    pub metrics: Option<WorkerMetrics>,
    pub cmd_tx: Option<CommandSender>,
}

#[derive(Default)]
pub struct WorkerRegistry {
    workers: RwLock<HashMap<String, WorkerHandle>>,
    desired: RwLock<HashMap<String, WorkerConfig>>,
    desired_names: RwLock<HashMap<String, NameOverride>>,
}

fn now() -> i64 {
    Utc::now().timestamp()
}

async fn send_command(tx: CommandSender, cmd: server_command::Cmd) -> Result<(), Status> {
    match tx
        .send_timeout(Ok(ServerCommand { cmd: Some(cmd) }), SEND_TIMEOUT)
        .await
    {
        Ok(()) => Ok(()),
        Err(mpsc::error::SendTimeoutError::Timeout(_)) => {
            Err(Status::unavailable("worker is not accepting commands"))
        }
        Err(mpsc::error::SendTimeoutError::Closed(_)) => {
            Err(Status::unavailable("worker disconnected"))
        }
    }
}

impl WorkerRegistry {
    pub async fn register(
        &self,
        id: String,
        name: Option<String>,
        reported: WorkerConfig,
        cmd_tx: CommandSender,
    ) -> Result<(), Status> {
        let desired_name = self
            .desired_names
            .write()
            .await
            .entry(id.clone())
            .or_default()
            .clone();
        let desired_name = desired_name.lock().await;
        let effective = self
            .desired
            .read()
            .await
            .get(&id)
            .cloned()
            .unwrap_or(reported);

        let name = desired_name
            .as_ref()
            .map_or(name, |pinned| pinned.name.clone());

        self.workers.write().await.insert(
            id,
            WorkerHandle {
                name,
                online: true,
                last_seen: now(),
                config: effective.clone(),
                metrics: None,
                cmd_tx: Some(cmd_tx.clone()),
            },
        );
        send_command(cmd_tx.clone(), server_command::Cmd::SetConfig(effective)).await?;
        if let Some(pinned) = desired_name.clone() {
            send_command(cmd_tx, server_command::Cmd::SetName(pinned)).await?;
        }
        Ok(())
    }

    // Only the session that owns the handle may change it: a reconnect replaces the sender.
    pub async fn mark_offline(&self, id: &str, session: &CommandSender) {
        if let Some(h) = self.workers.write().await.get_mut(id)
            && h.owned_by(session)
        {
            h.online = false;
            h.last_seen = now();
            h.cmd_tx = None;
        }
    }

    pub async fn heartbeat(&self, id: &str, session: &CommandSender, metrics: WorkerMetrics) {
        if let Some(h) = self.workers.write().await.get_mut(id)
            && h.owned_by(session)
        {
            h.metrics = Some(metrics);
            h.last_seen = now();
            h.online = true;
        }
    }

    pub async fn set_config(&self, id: &str, config: WorkerConfig) -> Result<(), Status> {
        let tx = {
            let mut workers = self.workers.write().await;
            let handle = workers
                .get_mut(id)
                .ok_or_else(|| Status::not_found("unknown worker"))?;
            handle.config = config.clone();
            handle.cmd_tx.clone()
        };
        self.desired
            .write()
            .await
            .insert(id.to_string(), config.clone());

        // An offline worker picks the pinned config up when it re-registers.
        match tx {
            Some(tx) => send_command(tx, server_command::Cmd::SetConfig(config)).await,
            None => Ok(()),
        }
    }

    pub async fn set_name(&self, id: &str, name: Option<String>) -> Result<(), Status> {
        let desired_name = self
            .desired_names
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| Status::not_found("unknown worker"))?;
        let mut desired_name = desired_name.lock().await;
        let command = SetName { name };
        let tx = {
            let mut workers = self.workers.write().await;
            let handle = workers
                .get_mut(id)
                .ok_or_else(|| Status::not_found("unknown worker"))?;
            handle.name.clone_from(&command.name);
            *desired_name = Some(command.clone());
            handle.cmd_tx.clone()
        };

        match tx {
            Some(tx) => send_command(tx, server_command::Cmd::SetName(command)).await,
            None => Ok(()),
        }
    }

    pub async fn list(&self) -> WorkerList {
        let workers = self.workers.read().await;
        WorkerList {
            workers: workers.iter().map(|(id, h)| h.to_info(id)).collect(),
        }
    }

    pub async fn get(&self, id: &str) -> Result<WorkerInfo, Status> {
        self.workers
            .read()
            .await
            .get(id)
            .map(|h| h.to_info(id))
            .ok_or_else(|| Status::not_found("unknown worker"))
    }

    async fn dispatch_to(&self, worker_id: &str, cmd: server_command::Cmd) -> Result<(), Status> {
        let tx = {
            let workers = self.workers.read().await;
            let handle = workers
                .get(worker_id)
                .ok_or_else(|| Status::not_found("unknown worker"))?;
            handle
                .cmd_tx
                .clone()
                .ok_or_else(|| Status::unavailable("worker offline"))?
        };
        send_command(tx, cmd).await
    }

    pub async fn dispatch_ping(
        &self,
        worker_id: &str,
        ip: String,
        port: i32,
        with_connection: bool,
    ) -> Result<(), Status> {
        self.dispatch_to(
            worker_id,
            server_command::Cmd::Ping(PingTask {
                ip,
                port,
                with_connection,
            }),
        )
        .await
    }

    pub async fn dispatch_scan_to(
        &self,
        worker_id: &str,
        ip: String,
        port: i32,
    ) -> Result<(), Status> {
        self.dispatch_to(worker_id, server_command::Cmd::Scan(ScanTask { ip, port }))
            .await
    }

    pub async fn send_control(&self, worker_id: &str, control: i32) -> Result<(), Status> {
        self.dispatch_to(worker_id, server_command::Cmd::Control(control))
            .await
    }
}

impl WorkerHandle {
    fn owned_by(&self, session: &CommandSender) -> bool {
        self.cmd_tx
            .as_ref()
            .is_some_and(|t| t.same_channel(session))
    }

    fn to_info(&self, id: &str) -> WorkerInfo {
        WorkerInfo {
            worker_id: id.to_string(),
            name: self.name.clone(),
            online: self.online,
            last_seen_unix: self.last_seen,
            config: Some(self.config.clone()),
            metrics: self.metrics,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use super::*;
    use futures::poll;
    use tonic::Code;

    fn channel() -> (CommandSender, mpsc::Receiver<Result<ServerCommand, Status>>) {
        mpsc::channel(4)
    }

    #[tokio::test]
    async fn stale_session_teardown_does_not_take_down_a_reconnect() {
        let reg = WorkerRegistry::default();
        let (old, _old_rx) = channel();
        let (new, _new_rx) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), old.clone())
            .await
            .unwrap();
        reg.register("w".into(), None, WorkerConfig::default(), new.clone())
            .await
            .unwrap();

        reg.mark_offline("w", &old).await;
        assert!(reg.get("w").await.unwrap().online);

        reg.mark_offline("w", &new).await;
        assert!(!reg.get("w").await.unwrap().online);
    }

    #[tokio::test]
    async fn stale_heartbeat_is_ignored() {
        let reg = WorkerRegistry::default();
        let (old, _old_rx) = channel();
        let (new, _new_rx) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), old.clone())
            .await
            .unwrap();
        reg.register("w".into(), None, WorkerConfig::default(), new)
            .await
            .unwrap();

        reg.heartbeat("w", &old, WorkerMetrics::default()).await;
        assert!(reg.get("w").await.unwrap().metrics.is_none());
    }

    #[tokio::test]
    async fn teardown_releases_the_command_sender() {
        let reg = WorkerRegistry::default();
        let (tx, mut rx) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), tx.clone())
            .await
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap().unwrap().cmd,
            Some(server_command::Cmd::SetConfig(_))
        ));
        reg.mark_offline("w", &tx).await;
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn config_for_unknown_worker_is_not_pinned() {
        let reg = WorkerRegistry::default();
        let cfg = WorkerConfig {
            threads: 9,
            ..Default::default()
        };
        let err = reg.set_config("ghost", cfg).await.unwrap_err();
        assert_eq!(err.code(), Code::NotFound);

        let (tx, mut rx) = channel();
        let reported = WorkerConfig {
            threads: 3,
            ..Default::default()
        };
        reg.register("ghost".into(), None, reported.clone(), tx)
            .await
            .unwrap();
        assert_eq!(
            rx.try_recv().unwrap().unwrap().cmd,
            Some(server_command::Cmd::SetConfig(reported))
        );
    }

    #[tokio::test]
    async fn config_for_offline_worker_applies_on_reconnect() {
        let reg = WorkerRegistry::default();
        let (tx, _rx) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), tx.clone())
            .await
            .unwrap();
        reg.mark_offline("w", &tx).await;

        let cfg = WorkerConfig {
            threads: 9,
            ..Default::default()
        };
        reg.set_config("w", cfg.clone()).await.unwrap();

        let (tx2, mut rx2) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), tx2)
            .await
            .unwrap();
        assert_eq!(
            rx2.try_recv().unwrap().unwrap().cmd,
            Some(server_command::Cmd::SetConfig(cfg))
        );
    }

    #[tokio::test]
    async fn dispatch_to_offline_worker_is_unavailable() {
        let reg = WorkerRegistry::default();
        let (tx, _rx) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), tx.clone())
            .await
            .unwrap();
        reg.mark_offline("w", &tx).await;
        let err = reg.send_control("w", 1).await.unwrap_err();
        assert_eq!(err.code(), Code::Unavailable);
    }

    #[tokio::test(start_paused = true)]
    async fn dispatch_times_out_when_worker_stops_reading() {
        let reg = WorkerRegistry::default();
        let (tx, mut rx) = mpsc::channel(1);
        reg.register("w".into(), None, WorkerConfig::default(), tx)
            .await
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap().unwrap().cmd,
            Some(server_command::Cmd::SetConfig(_))
        ));
        reg.send_control("w", 1).await.unwrap();
        let err = reg.send_control("w", 1).await.unwrap_err();
        assert_eq!(err.code(), Code::Unavailable);
    }

    #[tokio::test(start_paused = true)]
    async fn live_rename_follows_reconnect_replay_under_backpressure() {
        use server_command::Cmd;

        let reg = WorkerRegistry::default();
        let (old, _old_rx) = channel();
        reg.register("w".into(), None, WorkerConfig::default(), old.clone())
            .await
            .unwrap();
        reg.mark_offline("w", &old).await;
        let pinned = Some("Offline name".into());
        reg.set_name("w", pinned.clone()).await.unwrap();

        let (tx, mut rx) = mpsc::channel(1);
        let queued = ServerCommand {
            cmd: Some(Cmd::Control(1)),
        };
        tx.try_send(Ok(queued.clone())).unwrap();
        let mut reconnect = pin!(reg.register("w".into(), None, WorkerConfig::default(), tx));
        assert!(poll!(&mut reconnect).is_pending());
        let mut rename = pin!(reg.set_name("w", None));
        assert!(poll!(&mut rename).is_pending());

        let read_commands = async {
            assert_eq!(rx.recv().await.unwrap().unwrap(), queued);
            assert!(matches!(
                rx.recv().await.unwrap().unwrap().cmd,
                Some(Cmd::SetConfig(_))
            ));
            assert_eq!(
                rx.recv().await.unwrap().unwrap().cmd,
                Some(Cmd::SetName(SetName { name: pinned }))
            );
            assert_eq!(
                rx.recv().await.unwrap().unwrap().cmd,
                Some(Cmd::SetName(SetName { name: None }))
            );
        };
        let (registered, renamed, commands) = tokio::join!(
            reconnect,
            rename,
            tokio::time::timeout(SEND_TIMEOUT, read_commands)
        );
        registered.unwrap();
        renamed.unwrap();
        commands.unwrap();
        assert_eq!(reg.get("w").await.unwrap().name, None);
    }
}
