use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use lazy_static::lazy_static;
use rand::{RngExt, distr::Alphanumeric};
use serde::{Deserialize, Serialize};
use tonic::{Request, Status};

lazy_static! {
    pub static ref BACKEND_PASSWORD: Mutex<String> = Mutex::new(String::new());
    pub static ref BACKEND_SECRET: Mutex<String> = Mutex::new(String::new());
    pub static ref WORKER_TOKEN: Mutex<Option<String>> = Mutex::new(None);
    static ref RATE_LIMIT: Mutex<HashMap<String, RateLimitEntry>> = Mutex::new(HashMap::new());
}

pub static ALLOW_INSECURE_WORKERS: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub exp: usize,
    pub iat: usize,
}

pub fn jwt_encode(claims: &Claims) -> Result<String, Status> {
    let secret = BACKEND_SECRET
        .lock()
        .expect("secret mutex poisoned")
        .clone();
    encode(
        &Header::default(),
        claims,
        &EncodingKey::from_secret(secret.as_ref()),
    )
    .map_err(|_| Status::internal("failed to encode token"))
}

pub fn jwt_decode(token: &str) -> Result<Claims, ()> {
    let secret = BACKEND_SECRET
        .lock()
        .expect("secret mutex poisoned")
        .clone();
    decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_ref()),
        &Validation::default(),
    )
    .map(|data| data.claims)
    .map_err(|_| ())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u8 | ((a.len() ^ b.len()) >> 8) as u8;
    for (i, x) in a.iter().enumerate() {
        diff |= x ^ b.get(i).copied().unwrap_or(!x);
    }
    std::hint::black_box(diff) == 0 && a.len() == b.len()
}

pub fn verify_password(candidate: &str) -> bool {
    let expected = BACKEND_PASSWORD.lock().expect("password mutex poisoned");
    !expected.is_empty() && constant_time_eq(candidate.as_bytes(), expected.as_bytes())
}

fn bearer<T>(req: &Request<T>) -> Option<String> {
    let raw = req.metadata().get("authorization")?.to_str().ok()?;
    raw.strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .map(|s| s.to_string())
}

pub fn require_session<T>(req: &Request<T>) -> Result<Claims, Status> {
    let token = bearer(req).ok_or_else(|| Status::unauthenticated("missing token"))?;
    jwt_decode(&token).map_err(|_| Status::unauthenticated("invalid token"))
}

pub fn require_worker_token<T>(req: &Request<T>) -> Result<(), Status> {
    let expected = WORKER_TOKEN
        .lock()
        .expect("worker token mutex poisoned")
        .clone();
    let Some(expected) = expected else {
        if ALLOW_INSECURE_WORKERS.load(Ordering::Relaxed) {
            return Ok(());
        }
        return Err(Status::unauthenticated("worker authentication required"));
    };
    let token = bearer(req).ok_or_else(|| Status::unauthenticated("missing worker token"))?;
    if constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(Status::unauthenticated("invalid worker token"))
    }
}

// nginx overwrites X-Real-IP; X-Forwarded-For keeps client-supplied hops, so it is not trusted.
pub fn client_key<T>(req: &Request<T>) -> String {
    req.metadata()
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| req.remote_addr().map(|a| a.ip().to_string()))
        .unwrap_or_else(|| "unknown".to_string())
}

const MAX_ATTEMPTS: u32 = 5;
const WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_CLIENTS: usize = 10_000;
const OVERFLOW_KEY: &str = "\0overflow";

struct RateLimitEntry {
    attempts: u32,
    window_start: Instant,
}

fn check_rate_limit_in(map: &mut HashMap<String, RateLimitEntry>, ip: &str, now: Instant) -> bool {
    map.retain(|_, entry| now.duration_since(entry.window_start) < WINDOW);

    // Spoofed keys beyond the cap share one bucket, so the map and guess rate stay bounded.
    let key = if map.len() >= MAX_TRACKED_CLIENTS && !map.contains_key(ip) {
        OVERFLOW_KEY
    } else {
        ip
    };
    let entry = map.entry(key.to_owned()).or_insert(RateLimitEntry {
        attempts: 0,
        window_start: now,
    });
    entry.attempts += 1;
    entry.attempts <= MAX_ATTEMPTS
}

pub fn check_rate_limit(ip: &str) -> bool {
    let mut map = RATE_LIMIT.lock().expect("rate limit mutex poisoned");
    check_rate_limit_in(&mut map, ip, Instant::now())
}

pub fn generate_random_string(length: usize) -> String {
    let mut rng = rand::rng();
    (0..length)
        .map(|_| rng.sample(Alphanumeric) as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_compares_content_and_length() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secrets"));
        assert!(!constant_time_eq(b"secrets", b"secret"));
        assert!(!constant_time_eq(b"", b"x"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn rate_limit_blocks_after_max_attempts_and_resets() {
        let mut map = HashMap::new();
        let start = Instant::now();
        for _ in 0..MAX_ATTEMPTS {
            assert!(check_rate_limit_in(&mut map, "a", start));
        }
        assert!(!check_rate_limit_in(&mut map, "a", start));
        assert!(check_rate_limit_in(&mut map, "b", start));
        assert!(check_rate_limit_in(&mut map, "a", start + WINDOW));
    }

    #[test]
    fn spoofed_keys_past_the_cap_share_one_bucket() {
        let mut map = HashMap::new();
        let now = Instant::now();
        for i in 0..MAX_TRACKED_CLIENTS {
            check_rate_limit_in(&mut map, &format!("ip{i}"), now);
        }
        let allowed = (0..50)
            .filter(|i| check_rate_limit_in(&mut map, &format!("spoof{i}"), now))
            .count();
        assert_eq!(allowed, MAX_ATTEMPTS as usize);
        assert!(map.len() <= MAX_TRACKED_CLIENTS + 1);
    }

    #[test]
    fn x_forwarded_for_is_not_trusted() {
        let mut req = Request::new(());
        req.metadata_mut()
            .insert("x-forwarded-for", "1.1.1.1".parse().unwrap());
        assert_eq!(client_key(&req), "unknown");
        req.metadata_mut()
            .insert("x-real-ip", "2.2.2.2".parse().unwrap());
        assert_eq!(client_key(&req), "2.2.2.2");
    }
}
