use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::anyhow;
use proto::worker::{
    ScanResult, ServerFilter as PbFilter, WorkerMessage, fetch_update_targets_response::Kind,
    scan_result, worker_control_client::WorkerControlClient, worker_message,
};
use tokio::sync::{mpsc, watch};
use tokio_stream::StreamExt;
use tonic::{
    Request, Status,
    service::{Interceptor, interceptor::InterceptedService},
    transport::Channel,
};
use tracing::debug;

use super::convert::report_to_proto;
use crate::{
    engine::{UpdateTarget, UpdateTargetItem},
    outbox::{Outbox, OutboxStats},
    report::ScanReport,
};

const SEND_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct AuthInterceptor {
    pub(super) token: Option<String>,
}

impl Interceptor for AuthInterceptor {
    fn call(&mut self, mut req: Request<()>) -> Result<Request<()>, Status> {
        if let Some(t) = &self.token {
            let value = format!("Bearer {t}")
                .parse()
                .map_err(|_| Status::internal("invalid worker token"))?;
            req.metadata_mut().insert("authorization", value);
        }
        Ok(req)
    }
}

pub(crate) type Client = WorkerControlClient<InterceptedService<Channel, AuthInterceptor>>;

type Transport = (mpsc::Sender<WorkerMessage>, Client);

#[derive(Clone, Default)]
pub struct SessionLink {
    current: Arc<Mutex<Option<Transport>>>,
    ready_client: watch::Sender<Option<Client>>,
}

impl SessionLink {
    fn with_current<T>(&self, read: impl FnOnce(&mut Option<Transport>) -> T) -> T {
        read(&mut self.current.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(super) fn set(&self, tx: mpsc::Sender<WorkerMessage>, client: Client) {
        self.with_current(|current| {
            self.ready_client
                .send_if_modified(|ready| ready.take().is_some());
            *current = Some((tx, client));
        });
    }

    pub(super) fn mark_ready(&self) {
        self.with_current(|current| {
            self.ready_client.send_if_modified(|ready| {
                if ready.is_some() {
                    return false;
                }
                *ready = current.as_ref().map(|(_, client)| client.clone());
                ready.is_some()
            });
        });
    }

    pub(super) fn clear(&self) {
        self.with_current(|current| {
            self.ready_client.send_replace(None);
            *current = None;
        });
    }

    fn sender(&self) -> Option<mpsc::Sender<WorkerMessage>> {
        self.with_current(|current| current.as_ref().map(|(tx, _)| tx.clone()))
    }

    pub fn connected(&self) -> bool {
        self.with_current(|current| current.is_some())
    }
}

pub struct GrpcSink {
    link: SessionLink,
    outbox: Outbox,
}

impl GrpcSink {
    async fn send(&self, outcome: scan_result::Outcome) {
        let result_id = uuid::Uuid::new_v4().to_string();
        let msg = WorkerMessage {
            kind: Some(worker_message::Kind::Result(ScanResult {
                outcome: Some(outcome),
                result_id: result_id.clone(),
            })),
        };
        // See docs/adr/0006-durable-worker-results.md#delivery-and-acknowledgment
        self.outbox.add(&result_id, msg.clone()).await;
        let delivered = match self.link.sender() {
            Some(tx) => tx.send_timeout(msg, SEND_TIMEOUT).await.is_ok(),
            None => false,
        };
        if !delivered {
            debug!("no writable session; scan result retained in outbox for replay");
        }
    }

    pub async fn discovered(&self, report: ScanReport) {
        self.send(scan_result::Outcome::Discovered(report_to_proto(report)))
            .await;
    }

    pub async fn updated(&self, report: ScanReport) {
        self.send(scan_result::Outcome::Updated(report_to_proto(report)))
            .await;
    }

    pub async fn offline(&self, ip: &str, port: u16) {
        self.send(scan_result::Outcome::Offline(
            proto::worker::ServerOffline {
                ip: ip.to_string(),
                port: Some(i32::from(port)),
            },
        ))
        .await;
    }

    pub fn outbox_stats(&self) -> OutboxStats {
        self.outbox.stats()
    }
}

pub struct GrpcTargetSource {
    link: SessionLink,
    worker_id: String,
}

impl GrpcTargetSource {
    pub fn ready_client(&self) -> watch::Receiver<Option<Client>> {
        self.link.ready_client.subscribe()
    }

    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.link.ready_client.borrow().is_some()
    }

    pub async fn update_targets(
        &self,
        mut client: Client,
        filter: PbFilter,
    ) -> anyhow::Result<
        impl tokio_stream::Stream<Item = anyhow::Result<UpdateTargetItem>> + Send + use<>,
    > {
        let stream = client
            .fetch_update_targets(proto::worker::FetchUpdateTargetsRequest {
                worker_id: self.worker_id.clone(),
                filter: Some(filter),
            })
            .await?
            .into_inner();

        Ok(stream.map(|res| {
            let msg = res.map_err(anyhow::Error::from)?;
            match msg.kind {
                Some(Kind::Total(n)) => Ok(UpdateTargetItem::Total(n)),
                Some(Kind::Target(t)) => Ok(UpdateTargetItem::Target(UpdateTarget {
                    ip: t.ip,
                    port: t.port,
                    with_connection: t.with_connection,
                })),
                None => Err(anyhow!("empty FetchUpdateTargets frame")),
            }
        }))
    }
}

pub fn new_parts(worker_id: &str, outbox: Outbox) -> (GrpcSink, GrpcTargetSource, SessionLink) {
    let link = SessionLink::default();
    let sink = GrpcSink {
        link: link.clone(),
        outbox,
    };
    let targets = GrpcTargetSource {
        link: link.clone(),
        worker_id: worker_id.to_string(),
    };
    (sink, targets, link)
}
