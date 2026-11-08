use std::time::Duration;

use chrono::Utc;
use proto::api::{LoginRequest, LoginResponse};
use tonic::{Request, Status};

use crate::{
    auth::{self, Claims},
    state::AppState,
};

const SESSION_DURATION_HOURS: i64 = 24;
const WATCHTOWER_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
// Watchtower answers only after its pull and recreate finish.
const WATCHTOWER_TIMEOUT: Duration = Duration::from_secs(600);

pub fn login(request: Request<LoginRequest>) -> Result<LoginResponse, Status> {
    let ip = auth::client_key(&request);
    if !auth::check_rate_limit(&ip) {
        tracing::warn!("Rate limit exceeded for IP: {ip}");
        return Err(Status::resource_exhausted("too many attempts"));
    }

    if !auth::verify_password(&request.into_inner().password) {
        tracing::warn!("Failed login attempt from IP: {ip}");
        return Err(Status::unauthenticated("invalid password"));
    }

    let now = Utc::now();
    let exp = (now + chrono::Duration::hours(SESSION_DURATION_HOURS)).timestamp() as usize;
    let token = auth::jwt_encode(&Claims {
        exp,
        iat: now.timestamp() as usize,
    })?;
    Ok(LoginResponse { token })
}

pub async fn trigger_update(state: &AppState) -> Result<(), Status> {
    let cfg = state
        .watchtower
        .as_ref()
        .ok_or_else(|| Status::failed_precondition("watchtower is not configured"))?;

    let url = format!("{}/v1/update", cfg.url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .connect_timeout(WATCHTOWER_CONNECT_TIMEOUT)
        .timeout(WATCHTOWER_TIMEOUT)
        .build()
        .map_err(|e| {
            tracing::error!("watchtower client: {e}");
            Status::internal("could not build watchtower client")
        })?;
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("watchtower request failed: {e}");
            Status::unavailable("could not reach watchtower")
        })?;

    if !resp.status().is_success() {
        let code = resp.status();
        tracing::error!("watchtower returned {code}");
        return Err(Status::internal(format!("watchtower returned {code}")));
    }

    tracing::info!("triggered watchtower stack update");
    Ok(())
}
