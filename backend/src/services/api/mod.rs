mod advanced;
mod convert;
mod export;
mod players;
mod servers;
mod stats;
mod system;
mod workers;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod db_tests;
#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod server_stream_tests;

use std::{pin::Pin, sync::Arc, time::Duration};

use futures::Stream;
use proto::api::{
    AddAddrRequest, AddTargetListRequest, AdvancedPermissionRequest, AdvancedPlayerList,
    AdvancedQueue, AdvancedRunRequest, AdvancedRunResponse, AdvancedServerRequest,
    AdvancedStandRequest, ControlWorkerRequest, DeletePlayerRequest, Empty, ExportChunk,
    ExportServersRequest, GetWorkerRequest, LoginRequest, LoginResponse, OverwriteServerRequest,
    PingServerRequest, PlayerListRequest, PlayerListResponse, PlayerSearchRequest,
    PlayerSearchResponse, ServerDeleteRequest, ServerInfo, ServerInfoRequest, ServerListRequest,
    ServerListResponse, ServerSnapshotsRequest, ServerSnapshotsResponse, ServerSummary,
    ServerSummaryRequest, SetWorkerNameRequest, StatsResponse, UpdatePlayerRequest,
    UpdateServerRequest, UpdateWorkerConfigRequest, WorkerInfo, WorkerList, api_server::Api,
};
use tonic::{Request, Response, Status};

use crate::{
    auth::{self, Claims},
    database::{DatabaseWrapper, PooledConn},
    state::AppState,
};

pub struct ApiService {
    pub state: Arc<AppState>,
}

type Reply<T> = Result<Response<T>, Status>;
type RpcStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

fn db_err<E: std::fmt::Display>(context: &str, e: E) -> Status {
    tracing::error!("{context}: {e}");
    Status::internal("database error")
}

async fn conn(db: &DatabaseWrapper) -> Result<PooledConn, Status> {
    db.conn().await.map_err(|e| db_err("get conn", e))
}

fn require_affected(affected: usize, what: &str) -> Result<(), Status> {
    if affected == 0 {
        Err(Status::not_found(format!("{what} not found")))
    } else {
        Ok(())
    }
}

fn empty() -> Reply<Empty> {
    Ok(Response::new(Empty {}))
}

fn session_remaining(claims: &Claims) -> Duration {
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    Duration::from_secs((claims.exp as u64).saturating_sub(now))
}

fn until_session_expires<T: Send + 'static>(
    stream: impl Stream<Item = Result<T, Status>> + Send + 'static,
    claims: &Claims,
) -> RpcStream<T> {
    let expired = tokio::time::sleep(session_remaining(claims));
    Box::pin(futures::StreamExt::take_until(stream, Box::pin(expired)))
}

#[tonic::async_trait]
impl Api for ApiService {
    type StreamServerInfoStream = RpcStream<ServerInfo>;
    type StreamWorkersStream = RpcStream<WorkerList>;
    type ExportServersStream = RpcStream<ExportChunk>;

    async fn login(&self, request: Request<LoginRequest>) -> Reply<LoginResponse> {
        system::login(request).map(Response::new)
    }

    async fn me(&self, request: Request<Empty>) -> Reply<Empty> {
        auth::require_session(&request)?;
        empty()
    }

    async fn trigger_update(&self, request: Request<Empty>) -> Reply<Empty> {
        auth::require_session(&request)?;
        Err(Status::unimplemented(
            "stack updates are managed by the operator with Docker Compose",
        ))
    }

    async fn get_stats(&self, request: Request<Empty>) -> Reply<StatsResponse> {
        auth::require_session(&request)?;
        Ok(Response::new(stats::get(&self.state.db).await?))
    }

    async fn list_servers(&self, request: Request<ServerListRequest>) -> Reply<ServerListResponse> {
        auth::require_session(&request)?;
        let body = request.into_inner();
        Ok(Response::new(servers::list(&self.state.db, body).await?))
    }

    async fn get_server_info(&self, request: Request<ServerInfoRequest>) -> Reply<ServerInfo> {
        auth::require_session(&request)?;
        let server_id = request.into_inner().server_id;
        Ok(Response::new(
            servers::load_info(&self.state.db, server_id).await?,
        ))
    }

    async fn stream_server_info(
        &self,
        request: Request<ServerInfoRequest>,
    ) -> Reply<Self::StreamServerInfoStream> {
        let claims = auth::require_session(&request)?;
        let server_id = request.into_inner().server_id;
        let stream = servers::stream_info(self.state.clone(), server_id).await?;
        Ok(Response::new(until_session_expires(stream, &claims)))
    }

    async fn get_server_snapshots(
        &self,
        request: Request<ServerSnapshotsRequest>,
    ) -> Reply<ServerSnapshotsResponse> {
        auth::require_session(&request)?;
        let body = request.into_inner();
        Ok(Response::new(
            servers::snapshots(&self.state.db, body).await?,
        ))
    }

    async fn get_server_summary(
        &self,
        request: Request<ServerSummaryRequest>,
    ) -> Reply<ServerSummary> {
        auth::require_session(&request)?;
        let id = request.into_inner().server_id;
        Ok(Response::new(servers::summary(&self.state.db, id).await?))
    }

    async fn export_servers(
        &self,
        request: Request<ExportServersRequest>,
    ) -> Reply<Self::ExportServersStream> {
        let claims = auth::require_session(&request)?;
        let stream = export::stream(self.state.db.clone(), request.into_inner())?;
        Ok(Response::new(until_session_expires(stream, &claims)))
    }

    async fn update_server(&self, request: Request<UpdateServerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        servers::update(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn overwrite_server(&self, request: Request<OverwriteServerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        servers::overwrite(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn delete_server(&self, request: Request<ServerDeleteRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        servers::delete(&self.state, request.into_inner().id).await?;
        empty()
    }

    async fn ping_server(&self, request: Request<PingServerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        workers::ping_server(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn add_target(&self, request: Request<AddAddrRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        workers::add_target(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn add_target_list(&self, request: Request<AddTargetListRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        workers::add_target_list(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn list_advanced(&self, request: Request<Empty>) -> Reply<AdvancedQueue> {
        auth::require_session(&request)?;
        advanced::list(&self.state).await.map(Response::new)
    }

    async fn promote_to_advanced(&self, request: Request<AdvancedServerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        advanced::promote(&self.state.db, request.into_inner().server_id).await?;
        empty()
    }

    async fn remove_from_advanced(&self, request: Request<AdvancedServerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        advanced::remove(&self.state.db, request.into_inner().server_id).await?;
        empty()
    }

    async fn register_advanced_stand(
        &self,
        request: Request<AdvancedStandRequest>,
    ) -> Reply<Empty> {
        auth::require_session(&request)?;
        advanced::register_stand(&self.state, request.into_inner().port).await?;
        empty()
    }

    async fn run_advanced_checks(
        &self,
        request: Request<AdvancedRunRequest>,
    ) -> Reply<AdvancedRunResponse> {
        auth::require_session(&request)?;
        advanced::run(&self.state, request.into_inner().server_ids)
            .await
            .map(Response::new)
    }

    async fn list_advanced_players(
        &self,
        request: Request<AdvancedServerRequest>,
    ) -> Reply<AdvancedPlayerList> {
        auth::require_session(&request)?;
        advanced::list_players(&self.state.db, request.into_inner().server_id)
            .await
            .map(Response::new)
    }

    async fn set_advanced_player_permission(
        &self,
        request: Request<AdvancedPermissionRequest>,
    ) -> Reply<Empty> {
        auth::require_session(&request)?;
        advanced::set_permission(&self.state.db, request.into_inner()).await?;
        empty()
    }

    async fn list_players(&self, request: Request<PlayerListRequest>) -> Reply<PlayerListResponse> {
        auth::require_session(&request)?;
        let id = request.into_inner().server_id;
        Ok(Response::new(players::list(&self.state.db, id).await?))
    }

    async fn search_players(
        &self,
        request: Request<PlayerSearchRequest>,
    ) -> Reply<PlayerSearchResponse> {
        auth::require_session(&request)?;
        let body = request.into_inner();
        Ok(Response::new(players::search(&self.state.db, body).await?))
    }

    async fn update_player(&self, request: Request<UpdatePlayerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        players::update(&self.state.db, request.into_inner()).await?;
        empty()
    }

    async fn delete_player(&self, request: Request<DeletePlayerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        players::delete(&self.state.db, request.into_inner().id).await?;
        empty()
    }

    async fn list_workers(&self, request: Request<Empty>) -> Reply<WorkerList> {
        auth::require_session(&request)?;
        Ok(Response::new(self.state.registry.list().await))
    }

    async fn stream_workers(&self, request: Request<Empty>) -> Reply<Self::StreamWorkersStream> {
        let claims = auth::require_session(&request)?;
        let stream = workers::stream(self.state.registry.clone());
        Ok(Response::new(until_session_expires(stream, &claims)))
    }

    async fn get_worker(&self, request: Request<GetWorkerRequest>) -> Reply<WorkerInfo> {
        auth::require_session(&request)?;
        let id = request.into_inner().worker_id;
        Ok(Response::new(self.state.registry.get(&id).await?))
    }

    async fn update_worker_config(
        &self,
        request: Request<UpdateWorkerConfigRequest>,
    ) -> Reply<Empty> {
        auth::require_session(&request)?;
        workers::update_config(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn set_worker_name(&self, request: Request<SetWorkerNameRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        workers::set_name(&self.state, request.into_inner()).await?;
        empty()
    }

    async fn control_worker(&self, request: Request<ControlWorkerRequest>) -> Reply<Empty> {
        auth::require_session(&request)?;
        workers::control(&self.state, request.into_inner()).await?;
        empty()
    }
}
