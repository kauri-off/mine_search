use std::{pin::Pin, sync::Arc, time::Duration};

use futures::Stream;
use proto::worker::{
    Ack, FetchUpdateTargetsRequest, FetchUpdateTargetsResponse, ScanResult, ServerCommand,
    UpdateTarget, WorkerMessage, fetch_update_targets_response, scan_result, server_command,
    worker_control_server::WorkerControl, worker_message,
};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status, Streaming};

use crate::{
    auth, persistence,
    registry::CommandSender,
    server_filters::{self, ServerFilters},
    state::AppState,
};

#[cfg(test)]
mod runtime_tests;

const WRITER_QUEUE: usize = 1024;
const UPDATE_TARGET_BATCH: i64 = 1000;
const ACK_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_WORKER_ID_CHARS: usize = 128;
const MAX_WORKER_NAME_CHARS: usize = 128;

pub struct WorkerService {
    pub state: Arc<AppState>,
}

fn validate_register(id: &str, name: Option<&str>) -> Result<(), Status> {
    if id.is_empty() || id.chars().count() > MAX_WORKER_ID_CHARS {
        return Err(Status::invalid_argument("invalid worker_id"));
    }
    if name.is_some_and(|n| n.chars().count() > MAX_WORKER_NAME_CHARS) {
        return Err(Status::invalid_argument("worker name too long"));
    }
    Ok(())
}

fn internal_stream_error(context: &str, e: impl std::fmt::Display) -> Status {
    tracing::error!("{context}: {e}");
    Status::internal("database error")
}

#[tonic::async_trait]
impl WorkerControl for WorkerService {
    type SessionStream = Pin<Box<dyn Stream<Item = Result<ServerCommand, Status>> + Send>>;
    type FetchUpdateTargetsStream =
        Pin<Box<dyn Stream<Item = Result<FetchUpdateTargetsResponse, Status>> + Send>>;

    async fn session(
        &self,
        request: Request<Streaming<WorkerMessage>>,
    ) -> Result<Response<Self::SessionStream>, Status> {
        auth::require_worker_token(&request)?;

        let mut inbound = request.into_inner();
        let (cmd_tx, cmd_rx) = mpsc::channel::<Result<ServerCommand, Status>>(128);
        let state = self.state.clone();

        tokio::spawn(async move {
            let mut worker_id: Option<String> = None;

            let (result_tx, result_rx) = mpsc::channel::<ScanResult>(WRITER_QUEUE);
            let writer = tokio::spawn(writer_task(state.clone(), cmd_tx.clone(), result_rx));

            loop {
                let message = tokio::select! {
                    _ = cmd_tx.closed() => break,
                    message = inbound.message() => message,
                };
                match message {
                    Ok(Some(msg)) => match msg.kind {
                        Some(worker_message::Kind::Register(reg)) => {
                            if let Err(status) =
                                validate_register(&reg.worker_id, reg.name.as_deref())
                            {
                                let _ = cmd_tx.send(Err(status)).await;
                                break;
                            }
                            let id = reg.worker_id.clone();
                            if let Some(previous) = worker_id.as_ref().filter(|p| **p != id) {
                                state.registry.mark_offline(previous, &cmd_tx).await;
                            }
                            worker_id = Some(id.clone());
                            if let Err(status) = state.registry.register(reg, cmd_tx.clone()).await
                            {
                                tracing::debug!(worker = %id, "worker registration stream error: {status}");
                                let _ = cmd_tx.try_send(Err(status));
                                break;
                            }
                            tracing::info!(worker = %id, "worker registered");
                        }
                        Some(worker_message::Kind::Heartbeat(hb)) => {
                            if let (Some(id), Some(metrics)) = (worker_id.as_ref(), hb.metrics) {
                                state.registry.heartbeat(id, &cmd_tx, metrics).await;
                            }
                        }
                        Some(worker_message::Kind::Result(result)) => {
                            if result.result_id.trim().is_empty() {
                                tracing::warn!("dropping scan result with a blank result ID");
                                continue;
                            }
                            if let Err(mpsc::error::TrySendError::Full(_)) =
                                result_tx.try_send(result)
                            {
                                tracing::warn!(
                                    "db writer queue full; dropping scan result (worker will replay)"
                                );
                            }
                        }
                        Some(worker_message::Kind::AdvancedResult(result)) => {
                            if let Some(id) = &worker_id {
                                state.registry.complete_advanced(id, &cmd_tx, result).await;
                            }
                        }
                        None => {}
                    },
                    Ok(None) => break,
                    Err(e) => {
                        tracing::debug!("worker stream error: {e}");
                        break;
                    }
                }
            }

            if let Some(id) = worker_id {
                tracing::info!(worker = %id, "worker disconnected");
                state.registry.mark_offline(&id, &cmd_tx).await;
            }
            drop(result_tx);
            let _ = writer.await;
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(cmd_rx))))
    }

    async fn fetch_update_targets(
        &self,
        request: Request<FetchUpdateTargetsRequest>,
    ) -> Result<Response<Self::FetchUpdateTargetsStream>, Status> {
        auth::require_worker_token(&request)?;
        let req = request.into_inner();

        let with_connection = self
            .state
            .registry
            .get(&req.worker_id)
            .await
            .ok()
            .and_then(|w| w.config)
            .map(|c| c.update_with_connection)
            .unwrap_or(false);

        if let Some(filter) = req.filter.as_ref() {
            server_filters::validate_join_status(filter.join_status.as_deref())?;
        }
        let filters: ServerFilters = req
            .filter
            .as_ref()
            .map(ServerFilters::from)
            .unwrap_or_default();

        let (tx, rx) = mpsc::channel::<Result<FetchUpdateTargetsResponse, Status>>(256);
        let state = self.state.clone();
        tokio::spawn(async move {
            let total = match persistence::count_update_targets(&state.db, &filters).await {
                Ok(n) => n.max(0) as u64,
                Err(e) => {
                    let _ = tx
                        .send(Err(internal_stream_error("update targets", e)))
                        .await;
                    return;
                }
            };
            if tx
                .send(Ok(FetchUpdateTargetsResponse {
                    kind: Some(fetch_update_targets_response::Kind::Total(total)),
                }))
                .await
                .is_err()
            {
                return;
            }

            let mut after_id: Option<i32> = None;
            loop {
                let rows = match persistence::fetch_update_targets_batch(
                    &state.db,
                    &filters,
                    after_id,
                    UPDATE_TARGET_BATCH,
                )
                .await
                {
                    Ok(rows) => rows,
                    Err(e) => {
                        let _ = tx
                            .send(Err(internal_stream_error("update targets", e)))
                            .await;
                        return;
                    }
                };

                let got = rows.len();
                for row in rows {
                    after_id = Some(row.id);
                    let target = UpdateTarget {
                        ip: row.ip,
                        port: row.port,
                        with_connection,
                    };
                    if tx
                        .send(Ok(FetchUpdateTargetsResponse {
                            kind: Some(fetch_update_targets_response::Kind::Target(target)),
                        }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }

                if (got as i64) < UPDATE_TARGET_BATCH {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }
}

async fn writer_task(
    state: Arc<AppState>,
    cmd_tx: CommandSender,
    mut result_rx: mpsc::Receiver<ScanResult>,
) {
    while let Some(result) = result_rx.recv().await {
        let result_id = result.result_id;
        let outcome = match result.outcome {
            Some(scan_result::Outcome::Discovered(s)) => {
                persistence::persist_discovered(&state.db, s, &result_id).await
            }
            Some(scan_result::Outcome::Updated(s)) => {
                persistence::persist_updated(&state.db, s, &result_id).await
            }
            Some(scan_result::Outcome::Offline(o)) => {
                persistence::persist_offline(&state.db, &o.ip, o.port, &result_id).await
            }
            None => Ok(None),
        };
        match outcome {
            Ok(maybe_id) => {
                if let Some(server_id) = maybe_id {
                    state.events.notify(server_id);
                }
                let _ = cmd_tx
                    .send_timeout(
                        Ok(ServerCommand {
                            cmd: Some(server_command::Cmd::Ack(Ack { result_id })),
                        }),
                        ACK_SEND_TIMEOUT,
                    )
                    .await;
            }
            Err(e) => tracing::error!("failed to persist scan result: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_rejects_empty_or_oversized_identity() {
        assert!(validate_register("id", Some("name")).is_ok());
        assert!(validate_register("", None).is_err());
        assert!(validate_register(&"x".repeat(MAX_WORKER_ID_CHARS + 1), None).is_err());
        assert!(validate_register("id", Some(&"x".repeat(MAX_WORKER_NAME_CHARS + 1))).is_err());
    }
}
