use std::{sync::Arc, time::Duration};

use futures::Stream;
use proto::{
    api::{
        AddAddrRequest, AddTargetListRequest, ControlWorkerRequest, PingServerRequest,
        SetWorkerNameRequest, UpdateWorkerConfigRequest, WorkerList,
    },
    worker::{Control, WorkerConfig},
};
use tokio_stream::{StreamExt, wrappers::IntervalStream};
use tonic::Status;

use super::{convert::parse_addr, db_err};
use crate::{registry::WorkerRegistry, server_filters::validate_join_status, state::AppState};

const WORKER_POLL: Duration = Duration::from_secs(2);
const MAX_WORKER_NAME_CHARS: usize = 128;

pub fn stream(
    registry: Arc<WorkerRegistry>,
) -> impl Stream<Item = Result<WorkerList, Status>> + Send + 'static {
    IntervalStream::new(tokio::time::interval(WORKER_POLL)).then(move |_| {
        let registry = registry.clone();
        async move { Ok(registry.list().await) }
    })
}

pub async fn ping_server(state: &AppState, body: PingServerRequest) -> Result<(), Status> {
    let (ip, port) = crate::persistence::server_addr_by_id(&state.db, body.server_id)
        .await
        .map_err(|e| db_err("resolve server", e))?
        .ok_or_else(|| Status::not_found("server not found"))?;
    state
        .registry
        .dispatch_ping(&body.worker_id, ip, port, body.with_connection)
        .await
}

pub async fn add_target(state: &AppState, body: AddAddrRequest) -> Result<(), Status> {
    let (ip, port) = parse_addr(&body.addr)?;
    state
        .registry
        .dispatch_scan_to(&body.worker_id, ip, port)
        .await
}

pub async fn add_target_list(state: &AppState, body: AddTargetListRequest) -> Result<(), Status> {
    let parsed = body
        .targets
        .iter()
        .map(|t| parse_addr(&t.addr))
        .collect::<Result<Vec<_>, _>>()?;
    for (ip, port) in parsed {
        state
            .registry
            .dispatch_scan_to(&body.worker_id, ip, port)
            .await?;
    }
    Ok(())
}

fn validate_config(config: &WorkerConfig) -> Result<(), Status> {
    if config.threads < 0 {
        return Err(Status::invalid_argument("threads must not be negative"));
    }
    if config.update_module && config.update_interval_secs == 0 {
        return Err(Status::invalid_argument(
            "update_interval_secs must be positive when the update module is on",
        ));
    }
    let join_status = config
        .update_filter
        .as_ref()
        .and_then(|f| f.join_status.as_deref());
    validate_join_status(join_status)
}

pub async fn update_config(
    state: &AppState,
    body: UpdateWorkerConfigRequest,
) -> Result<(), Status> {
    let config = body
        .config
        .ok_or_else(|| Status::invalid_argument("missing config"))?;
    validate_config(&config)?;
    state.registry.set_config(&body.worker_id, config).await
}

fn normalize_name(name: Option<String>) -> Result<Option<String>, Status> {
    let name = name
        .map(|s| s.replace('\0', "").trim().to_string())
        .filter(|s| !s.is_empty());
    if name
        .as_ref()
        .is_some_and(|n| n.chars().count() > MAX_WORKER_NAME_CHARS)
    {
        return Err(Status::invalid_argument("worker name too long"));
    }
    Ok(name)
}

pub async fn set_name(state: &AppState, body: SetWorkerNameRequest) -> Result<(), Status> {
    let name = normalize_name(body.name)?;
    state.registry.set_name(&body.worker_id, name).await
}

fn validate_control(control: i32) -> Result<(), Status> {
    Control::try_from(control)
        .map(|_| ())
        .map_err(|_| Status::invalid_argument("unknown control"))
}

pub async fn control(state: &AppState, body: ControlWorkerRequest) -> Result<(), Status> {
    validate_control(body.control)?;
    state
        .registry
        .send_control(&body.worker_id, body.control)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::worker::ServerFilter;

    #[test]
    fn config_validation_rejects_hot_loops_and_bad_filters() {
        let ok = WorkerConfig {
            update_module: true,
            update_interval_secs: 60,
            ..Default::default()
        };
        assert!(validate_config(&ok).is_ok());
        assert!(
            validate_config(&WorkerConfig {
                threads: -1,
                ..Default::default()
            })
            .is_err()
        );
        let hot = WorkerConfig {
            update_module: true,
            ..Default::default()
        };
        assert!(validate_config(&hot).is_err());
        let typo = WorkerConfig {
            update_filter: Some(ServerFilter {
                join_status: Some("spofable".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(validate_config(&typo).is_err());
    }

    #[test]
    fn names_are_trimmed_cleared_and_bounded() {
        assert_eq!(
            normalize_name(Some("  a ".into())).unwrap().as_deref(),
            Some("a")
        );
        assert_eq!(normalize_name(Some("   ".into())).unwrap(), None);
        assert!(normalize_name(Some("x".repeat(MAX_WORKER_NAME_CHARS + 1))).is_err());
    }

    #[test]
    fn unknown_control_is_rejected() {
        assert!(validate_control(Control::PauseSearch as i32).is_ok());
        assert!(validate_control(99).is_err());
    }
}
