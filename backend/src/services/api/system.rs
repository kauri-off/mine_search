use chrono::Utc;
use proto::api::{LoginRequest, LoginResponse};
use tonic::{Request, Status};

use crate::auth::{self, Claims};

const SESSION_DURATION_HOURS: i64 = 24;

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
