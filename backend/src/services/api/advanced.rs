use std::{
    collections::HashMap,
    net::SocketAddrV4,
    sync::atomic::{AtomicI64, Ordering},
};

use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Nullable, Text},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use md5::{Digest, Md5};
use proto::{
    api::{
        AdvancedLoginOutcome as Outcome, AdvancedPingEvidence,
        AdvancedWhitelistEvidence as Whitelist, RefreshProbePermissionsRequest,
        RefreshProbePermissionsResponse,
    },
    worker::{
        AdvancedProbeFailure, AdvancedProbeOutcome, AdvancedProbeResult,
        advanced_probe_result::Result as ProbeResult,
    },
};
use tonic::Status;
use uuid::Uuid;
use worker::{
    is_probeable_ip,
    probe_profiles::MinecraftProfile,
    valid_port,
};

use super::{conn, db_err, players::MAX_SERVER_PLAYERS};
use crate::{
    database::{DatabaseWrapper, SqliteDb},
    persistence::now_micros,
    sanitize::{MAX_PLAYER_NAME_CHARS, MAX_VERSION_CHARS, clean_text},
    schema::{players, servers},
    state::AppState,
};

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

fn check_outcome(outcome: AdvancedProbeOutcome) -> Result<Outcome, Status> {
    match outcome {
        AdvancedProbeOutcome::EnteredPlay => Ok(Outcome::EnteredPlay),
        AdvancedProbeOutcome::Refused => Ok(Outcome::Refused),
        AdvancedProbeOutcome::AuthenticationRequired => Ok(Outcome::AuthenticationRequired),
        AdvancedProbeOutcome::ProfileOnly => Ok(Outcome::ProfileOnly),
        AdvancedProbeOutcome::Unavailable => Ok(Outcome::Unavailable),
        AdvancedProbeOutcome::Unsupported => Ok(Outcome::Unsupported),
        AdvancedProbeOutcome::Unspecified => Err(invalid_worker_result()),
    }
}

struct CheckResult {
    version_name: Option<String>,
    protocol: Option<i32>,
    known: Outcome,
    fresh: Outcome,
}

impl CheckResult {
    fn whitelist(&self) -> Whitelist {
        match (self.known, self.fresh) {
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
                let known = check_outcome(result.known_outcome())?;
                let fresh = check_outcome(result.fresh_outcome())?;
                Ok(Self {
                    version_name: result
                        .version_name
                        .map(|name| clean_text(&name, MAX_VERSION_CHARS))
                        .filter(|name| !name.is_empty()),
                    protocol: result.protocol,
                    known,
                    fresh,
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
    permission: i32,
) -> QueryResult<usize> {
    diesel::sql_query(
        "INSERT INTO server_probe_profiles (server_id, name, started_at, observed_at, permission_level)
         SELECT id, ?3, ?4, ?5, ?6 FROM servers WHERE id = ?1 AND address_revision = ?2
         ON CONFLICT(server_id, name) DO UPDATE SET
             started_at = excluded.started_at,
             observed_at = excluded.observed_at,
             permission_level = excluded.permission_level
         WHERE permission_level IS NULL OR excluded.started_at >= started_at",
    )
    .bind::<Integer, _>(target.server_id)
    .bind::<BigInt, _>(target.address_revision)
    .bind::<Text, _>(name)
    .bind::<BigInt, _>(started_at)
    .bind::<BigInt, _>(observed_at)
    .bind::<Integer, _>(permission)
    .execute(conn)
    .await
}

async fn store_check(
    db: &DatabaseWrapper,
    target: RunTarget,
    started_at: i64,
    result: CheckResult,
) -> Result<(), Status> {
    let rows = diesel::sql_query(
        "INSERT INTO server_probe_checks
            (server_id, started_at, checked_at, version_name, protocol, known_profile, fresh_profile, whitelist_evidence)
         SELECT id, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM servers
         WHERE id = ?1 AND address_revision = ?2",
    )
    .bind::<Integer, _>(target.server_id)
    .bind::<BigInt, _>(target.address_revision)
    .bind::<BigInt, _>(started_at)
    .bind::<BigInt, _>(now_micros())
    .bind::<Nullable<Text>, _>(&result.version_name)
    .bind::<Nullable<Integer>, _>(result.protocol)
    .bind::<Integer, _>(result.known as i32)
    .bind::<Integer, _>(result.fresh as i32)
    .bind::<Integer, _>(result.whitelist() as i32)
    .execute(&mut conn(db).await?)
    .await
    .map_err(|error| db_err("store Advanced ping", error))?;
    if rows == 0 {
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
    let name = {
        let mut db = conn(&state.db).await?;

        players::table
            .filter(players::server_id.eq(server_id))
            .order(players::last_seen_at.desc())
            .select(players::name)
            .first::<String>(&mut db)
            .await
            .optional()
            .map_err(|error| db_err("load last seen player", error))?
    };

    let known = match name.as_deref() {
        Some(name) => {
            let digest = Md5::digest(format!("OfflinePlayer:{name}"));
            let uuid = uuid::Builder::from_md5_bytes(digest.into()).into_uuid();
            MinecraftProfile::new(name, uuid)
        }
        None => MinecraftProfile::new(
            "MineSearchKnown",
            Uuid::from_u128(0x1553e2f8_8d66_3c59_9297_b9c9b45c8d06),
        ),
    };

    let fresh = MinecraftProfile::new(
        "MineSearchFresh",
        Uuid::from_u128(0x31ac7755_b384_3286_84f4_524147335052),
    );

    let profiles = [known, fresh];
    let result = worker.check(addr, &profiles).await?.try_into()?;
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
    if request.names.len() + request.profiles.len()
        > MAX_SERVER_PLAYERS as usize
        || request
            .names
            .iter()
            .chain(request.profiles.iter().map(|profile| &profile.nick))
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
    let mut requested_profiles = request
        .profiles
        .iter()
        .map(MinecraftProfile::from_wire)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Status::invalid_argument("profile UUID must contain 16 bytes"))?;
    requested_profiles.extend(request.names.into_iter().map(|name| {
        let digest = Md5::digest(format!("OfflinePlayer:{name}"));
        let uuid = uuid::Builder::from_md5_bytes(digest.into()).into_uuid();
        MinecraftProfile::new(name, uuid)
    }));
    let mut identities: HashMap<_, _> = requested_profiles
        .into_iter()
        .map(|profile| (profile.name, profile.uuid))
        .collect();
    if identities.is_empty() {
        return Ok(RefreshProbePermissionsResponse::default());
    }
    let roster = players::table
        .filter(players::server_id.eq(target.server_id))
        .filter(players::name.eq_any(identities.keys().map(String::as_str)))
        .select(players::name)
        .load::<String>(&mut conn(&state.db).await?)
        .await
        .map_err(|error| db_err("load permission refresh roster", error))?;
    let profiles: Vec<_> = roster
        .into_iter()
        .filter_map(|name| {
            identities
                .remove(&name)
                .map(|uuid| MinecraftProfile::new(name, uuid))
        })
        .collect();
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

    let mut expected: HashMap<_, _> = profiles
        .iter()
        .map(|profile| (profile.name.as_str(), profile.uuid))
        .collect();
    let attempted_profiles = profiles.len() as u32;
    let mut observations = Vec::with_capacity(result.observations.len().min(expected.len()));
    for observation in &result.observations {
        let (Some(identity), Some(level @ 0..=4)) =
            (&observation.profile, observation.permission_level)
        else {
            return Err(invalid_worker_result());
        };
        let profile = MinecraftProfile::from_wire(identity).map_err(|_| invalid_worker_result())?;
        if expected.remove(profile.name.as_str()) != Some(profile.uuid) {
            return Err(invalid_worker_result());
        }
        observations.push((identity.nick.as_str(), level as i32));
    }

    if store_permissions(&state.db, &target, started_at, &observations).await? {
        state.events.notify_probe_permissions(target.server_id);
    }
    Ok(RefreshProbePermissionsResponse {
        attempted_profiles,
        observed_profiles: result.observations.len() as u32,
        observations: result.observations,
    })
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
                changed +=
                    store_profile(conn, target, name, started_at, observed_at, permission).await?;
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
