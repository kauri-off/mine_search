use std::{collections::HashMap, iter, sync::Arc, time::Duration};

use chrono::Utc;
use proto::{
    api::{WorkerInfo, WorkerList},
    worker::{
        ADVANCED_PROBE_VERSION, AdvancedProbeResult, PingTask, Register, ScanTask, ServerCommand,
        SetName, WorkerConfig, WorkerMetrics, server_command,
    },
};
use tokio::{
    sync::{Mutex, RwLock, mpsc},
    time::timeout,
};
use tonic::Status;

use crate::database::DatabaseWrapper;
use advanced::AdvancedSession;
use desired::DesiredSettings;

mod advanced;
mod desired;

const SEND_TIMEOUT: Duration = Duration::from_secs(10);

pub type CommandSender = mpsc::Sender<Result<ServerCommand, Status>>;

pub struct WorkerHandle {
    pub name: Option<String>,
    pub online: bool,
    pub last_seen: i64,
    pub config: WorkerConfig,
    pub metrics: Option<WorkerMetrics>,
    pub cmd_tx: Option<CommandSender>,
    advanced: Option<Arc<AdvancedSession>>,
}

pub struct WorkerRegistry {
    db: Arc<DatabaseWrapper>,
    workers: RwLock<HashMap<String, WorkerHandle>>,
    operations: RwLock<HashMap<String, Arc<Mutex<()>>>>,
}

enum Edit {
    Config(WorkerConfig),
    Name(SetName),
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
    pub fn new(db: Arc<DatabaseWrapper>) -> Self {
        Self {
            db,
            workers: RwLock::default(),
            operations: RwLock::default(),
        }
    }

    pub async fn register(
        &self,
        registration: Register,
        cmd_tx: CommandSender,
    ) -> Result<(), Status> {
        let id = &registration.worker_id;
        let operation = self
            .operations
            .write()
            .await
            .entry(id.clone())
            .or_default()
            .clone();
        let _guard = operation.lock().await;
        let desired = desired::load(&self.db, id).await?;
        self.activate(registration, desired, cmd_tx).await
    }

    async fn activate(
        &self,
        registration: Register,
        desired: DesiredSettings,
        cmd_tx: CommandSender,
    ) -> Result<(), Status> {
        let config = desired.config.or(registration.config).unwrap_or_default();
        let name = desired
            .name
            .as_ref()
            .map_or(registration.name, |pinned| pinned.name.clone());
        let permits = timeout(
            SEND_TIMEOUT,
            cmd_tx.reserve_many(1 + usize::from(desired.name.is_some())),
        )
        .await
        .map_err(|_| Status::unavailable("worker is not accepting commands"))?
        .map_err(|_| Status::unavailable("worker disconnected"))?;

        let mut workers = self.workers.write().await;
        let previous = workers.insert(
            registration.worker_id,
            WorkerHandle {
                name,
                online: true,
                last_seen: now(),
                config: config.clone(),
                metrics: None,
                cmd_tx: Some(cmd_tx.clone()),
                advanced: (registration.advanced_probe_version == ADVANCED_PROBE_VERSION).then(
                    || {
                        Arc::new(AdvancedSession::new(
                            cmd_tx.clone(),
                            registration.supports_permission_refresh,
                        ))
                    },
                ),
            },
        );
        if let Some(advanced) = previous.and_then(|worker| worker.advanced) {
            advanced.close();
        }
        let commands = iter::once(server_command::Cmd::SetConfig(config))
            .chain(desired.name.map(server_command::Cmd::SetName));
        for (permit, cmd) in permits.zip(commands) {
            permit.send(Ok(ServerCommand { cmd: Some(cmd) }));
        }
        Ok(())
    }

    // See docs/adr/0004-worker-control-and-reporting.md#worker-initiated-control
    pub async fn mark_offline(&self, id: &str, session: &CommandSender) {
        if let Some(h) = self.workers.write().await.get_mut(id)
            && h.owned_by(session)
        {
            h.online = false;
            h.last_seen = now();
            h.cmd_tx = None;
            if let Some(advanced) = h.advanced.take() {
                advanced.close();
            }
        }
    }

    pub async fn advanced_session(&self, id: &str) -> Result<Arc<AdvancedSession>, Status> {
        let workers = self.workers.read().await;
        let handle = workers
            .get(id)
            .ok_or_else(|| Status::not_found("unknown worker"))?;
        if handle.cmd_tx.as_ref().is_none_or(CommandSender::is_closed) {
            return Err(Status::unavailable("selected worker is offline"));
        }
        handle.advanced.clone().ok_or_else(|| {
            Status::failed_precondition("selected worker does not support Advanced checks")
        })
    }

    pub async fn complete_advanced(
        &self,
        id: &str,
        session: &CommandSender,
        result: AdvancedProbeResult,
    ) {
        if let Some(handle) = self.workers.read().await.get(id)
            && handle.owned_by(session)
            && let Some(advanced) = &handle.advanced
        {
            advanced.complete(result);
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

    pub async fn set_config(
        self: &Arc<Self>,
        id: &str,
        config: WorkerConfig,
    ) -> Result<(), Status> {
        self.accept_edit(id, Edit::Config(config)).await
    }

    pub async fn set_name(self: &Arc<Self>, id: &str, name: Option<String>) -> Result<(), Status> {
        self.accept_edit(id, Edit::Name(SetName { name })).await
    }

    async fn accept_edit(self: &Arc<Self>, id: &str, edit: Edit) -> Result<(), Status> {
        let operation = self
            .operations
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| Status::not_found("unknown worker"))?;
        let guard = operation.lock_owned().await;
        if !self.workers.read().await.contains_key(id) {
            return Err(Status::not_found("unknown worker"));
        }

        let registry = self.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            let _guard = guard;
            edit.persist(&registry.db, &id).await?;
            let (tx, command) = {
                let mut workers = registry.workers.write().await;
                let handle = workers.get_mut(&id).expect("known worker");
                let command = match edit {
                    Edit::Config(config) => {
                        handle.config.clone_from(&config);
                        server_command::Cmd::SetConfig(config)
                    }
                    Edit::Name(name) => {
                        handle.name.clone_from(&name.name);
                        server_command::Cmd::SetName(name)
                    }
                };
                (handle.cmd_tx.clone(), command)
            };
            if let Some(tx) = tx
                && let Err(status) = send_command(tx, command).await
            {
                tracing::debug!(worker = %id, "accepted worker edit will replay on reconnect: {status}");
            }
            Ok(())
        })
        .await
        .map_err(|error| {
            tracing::error!("worker edit task: {error}");
            Status::internal("worker edit failed")
        })?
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
            supports_advanced_checks: self.advanced.is_some(),
            supports_permission_refresh: self
                .advanced
                .as_ref()
                .is_some_and(|session| session.supports_permission_refresh),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::Code;

    fn channel() -> (CommandSender, mpsc::Receiver<Result<ServerCommand, Status>>) {
        mpsc::channel(4)
    }

    fn registry() -> Arc<WorkerRegistry> {
        Arc::new(WorkerRegistry::new(Arc::new(DatabaseWrapper::establish(
            ":memory:",
        ))))
    }

    async fn activate(reg: &WorkerRegistry, tx: CommandSender) {
        reg.activate(
            Register {
                worker_id: "w".into(),
                ..Default::default()
            },
            DesiredSettings::default(),
            tx,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn stale_session_teardown_does_not_take_down_a_reconnect() {
        let reg = registry();
        let (old, _old_rx) = channel();
        let (new, _new_rx) = channel();
        activate(&reg, old.clone()).await;
        activate(&reg, new.clone()).await;

        reg.mark_offline("w", &old).await;
        assert!(reg.get("w").await.unwrap().online);

        reg.mark_offline("w", &new).await;
        assert!(!reg.get("w").await.unwrap().online);
    }

    #[tokio::test]
    async fn stale_heartbeat_is_ignored() {
        let reg = registry();
        let (old, _old_rx) = channel();
        let (new, _new_rx) = channel();
        activate(&reg, old.clone()).await;
        activate(&reg, new).await;

        reg.heartbeat("w", &old, WorkerMetrics::default()).await;
        assert!(reg.get("w").await.unwrap().metrics.is_none());
    }

    #[tokio::test]
    async fn teardown_releases_the_command_sender() {
        let reg = registry();
        let (tx, mut rx) = channel();
        activate(&reg, tx.clone()).await;
        assert!(matches!(
            rx.try_recv().unwrap().unwrap().cmd,
            Some(server_command::Cmd::SetConfig(_))
        ));
        reg.mark_offline("w", &tx).await;
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn edits_for_unknown_workers_are_rejected() {
        let reg = registry();
        let err = reg
            .set_config("ghost", WorkerConfig::default())
            .await
            .unwrap_err();
        assert_eq!(err.code(), Code::NotFound);
        let err = reg.set_name("ghost", None).await.unwrap_err();
        assert_eq!(err.code(), Code::NotFound);
    }

    #[tokio::test]
    async fn dispatch_to_offline_worker_is_unavailable() {
        let reg = registry();
        let (tx, _rx) = channel();
        activate(&reg, tx.clone()).await;
        reg.mark_offline("w", &tx).await;
        let err = reg.send_control("w", 1).await.unwrap_err();
        assert_eq!(err.code(), Code::Unavailable);
    }

    #[tokio::test(start_paused = true)]
    async fn dispatch_times_out_when_worker_stops_reading() {
        let reg = registry();
        let (tx, mut rx) = mpsc::channel(1);
        activate(&reg, tx).await;
        assert!(matches!(
            rx.try_recv().unwrap().unwrap().cmd,
            Some(server_command::Cmd::SetConfig(_))
        ));
        reg.send_control("w", 1).await.unwrap();
        let err = reg.send_control("w", 1).await.unwrap_err();
        assert_eq!(err.code(), Code::Unavailable);
    }
}
