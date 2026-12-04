use std::{
    net::SocketAddrV4,
    sync::atomic::{AtomicI64, Ordering},
};

use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Nullable, Text},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use proto::{
    api::{
        AdvancedLoginOutcome as Outcome, AdvancedPingEvidence,
        AdvancedWhitelistEvidence as Whitelist, RefreshProbePermissionsRequest,
        RefreshProbePermissionsResponse,
    },
    worker::{
        AdvancedProbeAttempt, AdvancedProbeFailure, AdvancedProbeOutcome, AdvancedProbeResult,
        advanced_probe_result::Result as ProbeResult,
    },
};
use tonic::Status;
use worker::{is_probeable_ip, probe_profiles::SYNTHETIC_PROFILES, valid_port};

use super::{conn, db_err, players::MAX_SERVER_PLAYERS};
use crate::{
    database::{DatabaseWrapper, SqliteDb},
    persistence::now_micros,
    sanitize::{MAX_PLAYER_NAME_CHARS, MAX_VERSION_CHARS, clean_text},
    schema::{players, servers},
    state::AppState,
};

struct Observation {
    outcome: Outcome,
    permission: Option<i32>,
}

fn invalid_worker_result() -> Status {
    Status::data_loss("worker returned an invalid Advanced result")
}

fn worker_failure(failure: i32) -> Status {
    match AdvancedProbeFailure::try_from(failure) {
        Ok(AdvancedProbeFailure::TargetRejected) => {
            Status::failed_precondition("selected worker does not allow this target")
        }
        Ok(AdvancedProbeFailure::Busy) => Status::unavailable("selected worker is busy"),
        Ok(AdvancedProbeFailure::WorkerError) => {
            Status::unavailable("worker could not perform the Advanced probe")
        }
        _ => invalid_worker_result(),
    }
}

impl TryFrom<AdvancedProbeAttempt> for Observation {
    type Error = Status;

    fn try_from(attempt: AdvancedProbeAttempt) -> Result<Self, Status> {
        let outcome = match attempt.outcome() {
            AdvancedProbeOutcome::EnteredPlay => Outcome::EnteredPlay,
            AdvancedProbeOutcome::Refused => Outcome::Refused,
            AdvancedProbeOutcome::AuthenticationRequired => Outcome::AuthenticationRequired,
            AdvancedProbeOutcome::ProfileOnly => Outcome::ProfileOnly,
            AdvancedProbeOutcome::Unavailable => Outcome::Unavailable,
            AdvancedProbeOutcome::Unsupported => Outcome::Unsupported,
            AdvancedProbeOutcome::Unspecified => return Err(invalid_worker_result()),
        };
        let permission = match attempt.permission_level {
            Some(level @ 0..=4) if outcome == Outcome::EnteredPlay => Some(level as i32),
            None => None,
            _ => return Err(invalid_worker_result()),
        };
        Ok(Self {
            outcome,
            permission,
        })
    }
}

struct CheckResult {
    version_name: Option<String>,
    protocol: Option<i32>,
    known: Observation,
    fresh: Observation,
}

impl CheckResult {
    fn whitelist(&self) -> Whitelist {
        match (self.known.outcome, self.fresh.outcome) {
            (_, Outcome::EnteredPlay) => Whitelist::FreshProfileEntered,
            (Outcome::EnteredPlay, Outcome::Refused) => Whitelist::KnownEnteredFreshRefused,
            _ => Whitelist::Unknown,
        }
    }
}

impl TryFrom<AdvancedProbeResult> for CheckResult {
    type Error = Status;

    fn try_from(reply: AdvancedProbeResult) -> Result<Self, Status> {
        match reply.result {
            Some(ProbeResult::Completed(result)) => {
                let [known, fresh] = result
                    .attempts
                    .try_into()
                    .map_err(|_| invalid_worker_result())?;
                Ok(Self {
                    version_name: result
                        .version_name
                        .map(|name| clean_text(&name, MAX_VERSION_CHARS))
                        .filter(|name| !name.is_empty()),
                    protocol: result.protocol,
                    known: Observation::try_from(known)?,
                    fresh: Observation::try_from(fresh)?,
                })
            }
            Some(ProbeResult::Failure(failure)) => Err(worker_failure(failure)),
            _ => Err(invalid_worker_result()),
        }
    }
}

struct RunTarget {
    server_id: i32,
    address_revision: i64,
    ip: String,
    port: i32,
}

impl RunTarget {
    fn probe_addr(&self) -> Result<SocketAddrV4, Status> {
        let ineligible =
            || Status::failed_precondition("server address is ineligible for Advanced probes");
        if !is_probeable_ip(&self.ip) {
            return Err(ineligible());
        }
        Ok(SocketAddrV4::new(
            self.ip.parse().map_err(|_| ineligible())?,
            valid_port(self.port).ok_or_else(ineligible)?,
        ))
    }
}

fn address_changed() -> Status {
    Status::aborted("server was deleted or its address changed")
}

fn probe_started_at() -> i64 {
    static LAST_START: AtomicI64 = AtomicI64::new(0);
    let now = now_micros();
    let next = |previous| now.max(previous + 1);
    let previous = LAST_START
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
            Some(next(previous))
        })
        .expect("probe start always advances");
    next(previous)
}

async fn load_target(db: &DatabaseWrapper, server_id: i32) -> Result<RunTarget, Status> {
    let (ip, port, address_revision) = servers::table
        .find(server_id)
        .select((servers::ip, servers::port, servers::address_revision))
        .first::<(String, i32, i64)>(&mut conn(db).await?)
        .await
        .optional()
        .map_err(|error| db_err("load probe target", error))?
        .ok_or_else(|| Status::not_found("server not found"))?;
    Ok(RunTarget {
        server_id,
        address_revision,
        ip,
        port,
    })
}

async fn store_profile(
    conn: &mut SqliteDb,
    target: &RunTarget,
    name: &str,
    started_at: i64,
    observed_at: i64,
    permission: Option<i32>,
) -> QueryResult<usize> {
    diesel::sql_query(
        "INSERT INTO server_probe_profiles (server_id, name, started_at, observed_at, permission_level)
         SELECT id, ?3, ?4, ?5, ?6 FROM servers WHERE id = ?1 AND address_revision = ?2
         ON CONFLICT(server_id, name) DO UPDATE SET
             started_at = excluded.started_at,
             observed_at = excluded.observed_at,
             permission_level = excluded.permission_level
         WHERE (permission_level IS NULL AND excluded.permission_level IS NOT NULL)
            OR (excluded.started_at >= started_at
                AND (excluded.permission_level IS NOT NULL OR permission_level IS NULL))",
    )
    .bind::<Integer, _>(target.server_id)
    .bind::<BigInt, _>(target.address_revision)
    .bind::<Text, _>(name)
    .bind::<BigInt, _>(started_at)
    .bind::<BigInt, _>(observed_at)
    .bind::<Nullable<Integer>, _>(permission)
    .execute(conn)
    .await
}

async fn store_check(
    db: &DatabaseWrapper,
    target: RunTarget,
    started_at: i64,
    result: CheckResult,
) -> Result<(), Status> {
    let mut conn = conn(db).await?;
    let checked_at = now_micros();
    let stored = conn
        .transaction::<_, diesel::result::Error, _>(async |conn| {
            let inserted = diesel::sql_query(
                "INSERT INTO server_probe_checks
                    (server_id, started_at, checked_at, version_name, protocol, known_profile, fresh_profile, whitelist_evidence)
                 SELECT id, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM servers
                 WHERE id = ?1 AND address_revision = ?2",
            )
            .bind::<Integer, _>(target.server_id)
            .bind::<BigInt, _>(target.address_revision)
            .bind::<BigInt, _>(started_at)
            .bind::<BigInt, _>(checked_at)
            .bind::<Nullable<Text>, _>(&result.version_name)
            .bind::<Nullable<Integer>, _>(result.protocol)
            .bind::<Integer, _>(result.known.outcome as i32)
            .bind::<Integer, _>(result.fresh.outcome as i32)
            .bind::<Integer, _>(result.whitelist() as i32)
            .execute(conn)
            .await?;
            if inserted == 0 {
                return Ok(false);
            }
            for (profile, observation) in SYNTHETIC_PROFILES.into_iter().zip([result.known, result.fresh]) {
                if observation.outcome == Outcome::EnteredPlay {
                    store_profile(conn, &target, profile.name, started_at, checked_at, observation.permission).await?;
                }
            }
            Ok(true)
        })
        .await
        .map_err(|error| db_err("store Advanced ping", error))?;
    if !stored {
        return Err(address_changed());
    }
    Ok(())
}

pub async fn ping(state: &AppState, server_id: i32, worker_id: &str) -> Result<(), Status> {
    if server_id <= 0 {
        return Err(Status::invalid_argument("server_id must be positive"));
    }
    if worker_id.trim().is_empty() {
        return Err(Status::invalid_argument(
            "select an online worker for Advanced ping",
        ));
    }
    let target = load_target(&state.db, server_id).await?;
    let addr = target.probe_addr()?;
    let worker = state.registry.advanced_session(worker_id).await?;
    let started_at = probe_started_at();
    let result = worker.check(addr, &SYNTHETIC_PROFILES).await?.try_into()?;
    store_check(&state.db, target, started_at, result).await?;
    state.events.notify_advanced_ping(server_id);
    Ok(())
}

pub async fn refresh_permissions(
    state: &AppState,
    request: RefreshProbePermissionsRequest,
) -> Result<RefreshProbePermissionsResponse, Status> {
    if request.server_id <= 0 {
        return Err(Status::invalid_argument("server_id must be positive"));
    }
    if request.worker_id.trim().is_empty() {
        return Err(Status::invalid_argument(
            "select an online worker for permission refresh",
        ));
    }
    if request.names.len() > MAX_SERVER_PLAYERS as usize + SYNTHETIC_PROFILES.len()
        || request
            .names
            .iter()
            .any(|name| name.chars().count() > MAX_PLAYER_NAME_CHARS)
    {
        return Err(Status::invalid_argument(
            "permission refresh roster exceeds its limits",
        ));
    }
    let target = load_target(&state.db, request.server_id).await?;
    if target.address_revision != request.address_revision {
        return Err(address_changed());
    }
    let mut profiles: Vec<_> = SYNTHETIC_PROFILES
        .into_iter()
        .filter(|profile| request.names.iter().any(|name| name == profile.name))
        .collect();
    if profiles.is_empty() {
        return Ok(RefreshProbePermissionsResponse::default());
    }
    let roster = players::table
        .filter(players::server_id.eq(target.server_id))
        .filter(players::name.eq_any(profiles.iter().map(|profile| profile.name)))
        .select(players::name)
        .load::<String>(&mut conn(&state.db).await?)
        .await
        .map_err(|error| db_err("load permission refresh roster", error))?;
    profiles.retain(|profile| roster.iter().any(|name| name == profile.name));
    if profiles.is_empty() {
        return Ok(RefreshProbePermissionsResponse::default());
    }
    let addr = target.probe_addr()?;
    let worker = state.registry.advanced_session(&request.worker_id).await?;
    let started_at = probe_started_at();
    let reply = worker.refresh_permissions(addr, &profiles).await?;
    let result = match reply.result {
        Some(ProbeResult::Permissions(result)) => result,
        Some(ProbeResult::Failure(failure)) => return Err(worker_failure(failure)),
        _ => return Err(invalid_worker_result()),
    };

    if result.attempts.len() != profiles.len() {
        return Err(invalid_worker_result());
    }
    let mut response = RefreshProbePermissionsResponse {
        attempted_profiles: profiles.len() as u32,
        observed_profiles: 0,
    };
    let mut observations = Vec::new();
    for (profile, attempt) in profiles.into_iter().zip(result.attempts) {
        if let Some(permission) = Observation::try_from(attempt)?.permission {
            observations.push((profile.name, permission));
            response.observed_profiles += 1;
        }
    }

    if store_permissions(&state.db, &target, started_at, &observations).await? {
        state.events.notify_probe_permissions(target.server_id);
    }
    Ok(response)
}

async fn store_permissions(
    db: &DatabaseWrapper,
    target: &RunTarget,
    started_at: i64,
    observations: &[(&str, i32)],
) -> Result<bool, Status> {
    let observed_at = now_micros();
    let (current, changed) = conn(db)
        .await?
        .transaction::<_, diesel::result::Error, _>(async |conn| {
            let mut changed = 0;
            for &(name, permission) in observations {
                changed += store_profile(
                    conn,
                    target,
                    name,
                    started_at,
                    observed_at,
                    Some(permission),
                )
                .await?;
            }
            let current = servers::table
                .find(target.server_id)
                .filter(servers::address_revision.eq(target.address_revision))
                .select(servers::id)
                .first::<i32>(conn)
                .await
                .optional()?
                .is_some();
            Ok((current, changed))
        })
        .await
        .map_err(|error| db_err("store probe permissions", error))?;
    if !current {
        return Err(address_changed());
    }
    Ok(changed > 0)
}

#[derive(QueryableByName)]
struct EvidenceRow {
    #[diesel(sql_type = Integer)]
    vanilla_entry: i32,
    #[diesel(sql_type = Integer)]
    whitelist_evidence: i32,
}

pub async fn evidence(
    conn: &mut SqliteDb,
    server_id: i32,
) -> QueryResult<Option<AdvancedPingEvidence>> {
    let row = diesel::sql_query(
        "SELECT vanilla_entry, whitelist_evidence FROM server_probe_checks
         WHERE server_id = ?1 ORDER BY entry_strength DESC, started_at DESC, id DESC LIMIT 1",
    )
    .bind::<Integer, _>(server_id)
    .get_result::<EvidenceRow>(conn)
    .await
    .optional()?;
    Ok(row.map(|row| AdvancedPingEvidence {
        vanilla_entry: row.vanilla_entry,
        whitelist_evidence: row.whitelist_evidence,
    }))
}
