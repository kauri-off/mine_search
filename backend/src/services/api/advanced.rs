use std::{
    collections::{BTreeMap, BTreeSet},
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use diesel::{
    dsl::exists,
    prelude::*,
    result::DatabaseErrorKind,
    sql_types::{BigInt, Integer, Nullable},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use proto::api::{
    AdvancedCheck, AdvancedEntry, AdvancedLoginOutcome as Outcome, AdvancedPermissionRequest,
    AdvancedPlayer, AdvancedPlayerList, AdvancedQueue, AdvancedRunFailure, AdvancedRunResponse,
    AdvancedWhitelistEvidence as Whitelist,
};
use tonic::Status;
use worker::advanced::{LocalProbeAttempt, LocalProbeOutcome, probe_configured_target};

use super::{
    conn,
    convert::{player_info, timestamp},
    db_err,
    players::MAX_SERVER_PLAYERS,
    require_affected,
};
use crate::{
    database::{DatabaseWrapper, SqliteDb},
    models::players::PlayerModel,
    persistence::now_micros,
    sanitize::{MAX_VERSION_CHARS, clean_text},
    schema::{advanced_checks, advanced_queue, players, servers},
    state::AppState,
};

const MAX_BATCH: usize = 4;
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const KNOWN_PROFILE: &str = "MineSearchKnown";
const FRESH_PROFILE: &str = "MineSearchFresh";

fn configured_target(state: &AppState, ip: &str, port: i32) -> Option<SocketAddrV4> {
    let candidate = SocketAddrV4::new(ip.parse().ok()?, u16::try_from(port).ok()?);
    state
        .advanced
        .config
        .allowed_targets
        .get(&candidate)
        .copied()
}

#[derive(Queryable)]
struct CheckRow {
    checked_at: i64,
    protocol: Option<i32>,
    known_profile: i32,
    fresh_profile: i32,
    whitelist_evidence: i32,
}

impl From<CheckRow> for AdvancedCheck {
    fn from(row: CheckRow) -> Self {
        Self {
            checked_at: timestamp(row.checked_at),
            protocol: row.protocol,
            known_profile: row.known_profile,
            fresh_profile: row.fresh_profile,
            whitelist_evidence: row.whitelist_evidence,
        }
    }
}

pub async fn list(state: &AppState) -> Result<AdvancedQueue, Status> {
    let mut conn = conn(&state.db).await?;
    let rows = advanced_queue::table
        .inner_join(servers::table)
        .left_join(advanced_checks::table)
        .select((
            servers::id,
            servers::ip,
            servers::port,
            servers::version_name,
            servers::development_only,
            advanced_queue::version_name,
            (
                advanced_checks::checked_at,
                advanced_checks::protocol,
                advanced_checks::known_profile,
                advanced_checks::fresh_profile,
                advanced_checks::whitelist_evidence,
            )
                .nullable(),
        ))
        .order((servers::id.asc(), advanced_checks::id.desc()))
        .load::<(
            i32,
            String,
            i32,
            String,
            bool,
            Option<String>,
            Option<CheckRow>,
        )>(&mut conn)
        .await
        .map_err(|error| db_err("list Advanced entries", error))?;

    let mut entries: Vec<AdvancedEntry> = Vec::new();
    for (server_id, ip, port, catalog_version, development_only, checked_version, check) in rows {
        if entries
            .last()
            .is_none_or(|entry| entry.server_id != server_id)
        {
            entries.push(AdvancedEntry {
                server_id,
                can_run: configured_target(state, &ip, port).is_some(),
                ip,
                port,
                version_name: checked_version.unwrap_or(catalog_version),
                checks: Vec::new(),
                development_only,
            });
        }
        if let Some(check) = check {
            entries.last_mut().unwrap().checks.push(check.into());
        }
    }

    Ok(AdvancedQueue {
        entries,
        development_ports: state
            .advanced
            .config
            .allowed_targets
            .iter()
            .filter(|target| *target.ip() == Ipv4Addr::LOCALHOST)
            .map(|target| u32::from(target.port()))
            .collect(),
    })
}

async fn enroll(conn: &mut SqliteDb, server_id: i32) -> QueryResult<()> {
    diesel::insert_into(advanced_queue::table)
        .values(advanced_queue::server_id.eq(server_id))
        .on_conflict(advanced_queue::server_id)
        .do_nothing()
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn promote(db: &DatabaseWrapper, server_id: i32) -> Result<(), Status> {
    let mut conn = conn(db).await?;
    enroll(&mut conn, server_id)
        .await
        .map_err(|error| match error {
            diesel::result::Error::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, _) => {
                Status::not_found("server not found")
            }
            _ => db_err("promote to Advanced", error),
        })
}

pub async fn remove(db: &DatabaseWrapper, server_id: i32) -> Result<(), Status> {
    diesel::delete(advanced_queue::table.filter(advanced_queue::server_id.eq(server_id)))
        .execute(&mut conn(db).await?)
        .await
        .map_err(|error| db_err("remove from Advanced", error))?;
    Ok(())
}

pub async fn register_stand(state: &AppState, port: u32) -> Result<(), Status> {
    let port = u16::try_from(port)
        .ok()
        .filter(|&port| port != 0)
        .ok_or_else(|| Status::invalid_argument("port out of range"))?;
    let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    if !state.advanced.config.allowed_targets.contains(&target) {
        return Err(Status::failed_precondition(
            "development port is not configured for Advanced",
        ));
    }

    let mut conn = conn(&state.db).await?;
    conn.transaction::<_, diesel::result::Error, _>(async |conn| {
        let ip = "127.0.0.1";
        let port = i32::from(port);
        let now = now_micros();
        diesel::insert_into(servers::table)
            .values((
                servers::ip.eq(ip),
                servers::port.eq(port),
                servers::version_name.eq(""),
                servers::protocol.eq(0),
                servers::description.eq("null"),
                servers::is_online_mode.eq(false),
                servers::is_online.eq(false),
                servers::created_at.eq(now),
                servers::updated_at.eq(now),
                servers::requires_mods.eq(false),
                servers::development_only.eq(true),
            ))
            .on_conflict((servers::ip, servers::port))
            .do_nothing()
            .execute(conn)
            .await?;
        let server_id = servers::table
            .filter(servers::ip.eq(ip).and(servers::port.eq(port)))
            .select(servers::id)
            .first(conn)
            .await?;
        enroll(conn, server_id).await
    })
    .await
    .map_err(|error| db_err("register Advanced development stand", error))
}

struct Observation {
    outcome: Outcome,
    permission: Option<u8>,
}

impl From<LocalProbeAttempt> for Observation {
    fn from(attempt: LocalProbeAttempt) -> Self {
        let outcome = match attempt.outcome {
            LocalProbeOutcome::EnteredPlay => Outcome::EnteredPlay,
            LocalProbeOutcome::Refused => Outcome::Refused,
            LocalProbeOutcome::AuthenticationRequired => Outcome::AuthenticationRequired,
            LocalProbeOutcome::ProfileOnly => Outcome::ProfileOnly,
            LocalProbeOutcome::Unavailable => Outcome::Unavailable,
            LocalProbeOutcome::Unsupported => Outcome::Unsupported,
        };
        Self {
            outcome,
            permission: attempt.permission_level,
        }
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

async fn probe(target: SocketAddrV4) -> CheckResult {
    match tokio::time::timeout(PROBE_TIMEOUT, probe_configured_target(target)).await {
        Ok(Ok(result)) => CheckResult {
            version_name: Some(clean_text(&result.version, MAX_VERSION_CHARS))
                .filter(|version| !version.is_empty()),
            protocol: Some(result.protocol),
            known: result.known_profile.into(),
            fresh: result.fresh_profile.into(),
        },
        _ => CheckResult {
            version_name: None,
            protocol: None,
            known: Observation {
                outcome: Outcome::Unavailable,
                permission: None,
            },
            fresh: Observation {
                outcome: Outcome::Unavailable,
                permission: None,
            },
        },
    }
}

struct RunTarget {
    server_id: i32,
    enrollment_id: i64,
    addr: SocketAddrV4,
}

async fn run_targets(
    state: &AppState,
    server_ids: Vec<i32>,
) -> Result<(Vec<RunTarget>, Vec<AdvancedRunFailure>), Status> {
    if server_ids.is_empty() || server_ids.len() > MAX_BATCH {
        return Err(Status::invalid_argument(format!(
            "select between 1 and {MAX_BATCH} Advanced servers"
        )));
    }
    let ids: BTreeSet<_> = server_ids.into_iter().collect();
    let mut conn = conn(&state.db).await?;
    let rows = advanced_queue::table
        .inner_join(servers::table)
        .filter(servers::id.eq_any(&ids))
        .select((servers::id, advanced_queue::id, servers::ip, servers::port))
        .load::<(i32, i64, String, i32)>(&mut conn)
        .await
        .map_err(|error| db_err("load Advanced check targets", error))?;

    let rows: BTreeMap<_, _> = rows
        .into_iter()
        .map(|(id, enrollment, ip, port)| (id, (enrollment, ip, port)))
        .collect();
    let mut targets = Vec::new();
    let mut failures = Vec::new();
    for server_id in ids {
        let message = match rows.get(&server_id) {
            Some((enrollment_id, ip, port)) => {
                if let Some(addr) = configured_target(state, ip, *port) {
                    targets.push(RunTarget {
                        server_id,
                        enrollment_id: *enrollment_id,
                        addr,
                    });
                    continue;
                }
                "server has no configured Advanced endpoint"
            }
            None => "server is not in the Advanced queue",
        };
        failures.push(AdvancedRunFailure {
            server_id,
            message: message.into(),
        });
    }
    Ok((targets, failures))
}

fn enrollment_changed() -> Status {
    Status::aborted("server was removed from Advanced or its address changed")
}

async fn store_player_observation(
    conn: &mut SqliteDb,
    server_id: i32,
    name: &str,
    level: i32,
    checked_at: i64,
) -> QueryResult<()> {
    diesel::insert_into(players::table)
        .values((
            players::server_id.eq(server_id),
            players::name.eq(name),
            players::last_seen_at.eq(checked_at),
            players::permission_only.eq(true),
            players::observed_permission_level.eq(level),
            players::observed_at.eq(checked_at),
        ))
        .on_conflict((players::server_id, players::name))
        .do_update()
        .set((
            players::observed_permission_level.eq(level),
            players::observed_at.eq(checked_at),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

async fn store_check(
    db: &DatabaseWrapper,
    target: &RunTarget,
    result: CheckResult,
) -> Result<(), Status> {
    let mut conn = conn(db).await?;
    let checked_at = now_micros();
    let stored = conn
        .transaction::<_, diesel::result::Error, _>(async |conn| {
            let inserted = diesel::sql_query(
                "INSERT INTO advanced_checks
                    (enrollment_id, checked_at, protocol, known_profile, fresh_profile, whitelist_evidence)
                 SELECT id, ?2, ?3, ?4, ?5, ?6 FROM advanced_queue WHERE id = ?1",
            )
            .bind::<BigInt, _>(target.enrollment_id)
            .bind::<BigInt, _>(checked_at)
            .bind::<Nullable<Integer>, _>(result.protocol)
            .bind::<Integer, _>(result.known.outcome as i32)
            .bind::<Integer, _>(result.fresh.outcome as i32)
            .bind::<Integer, _>(result.whitelist() as i32)
            .execute(conn)
            .await?;
            if inserted == 0 {
                return Ok(false);
            }
            if let Some(version) = result.version_name {
                diesel::update(advanced_queue::table.find(target.enrollment_id))
                    .set(advanced_queue::version_name.eq(version))
                    .execute(conn)
                    .await?;
            }
            for (name, observation) in [(KNOWN_PROFILE, result.known), (FRESH_PROFILE, result.fresh)] {
                if observation.outcome == Outcome::EnteredPlay
                    && let Some(level @ 0..=4) = observation.permission
                {
                    store_player_observation(conn, target.server_id, name, i32::from(level), checked_at)
                        .await?;
                }
            }
            Ok(true)
        })
        .await
        .map_err(|error| db_err("store Advanced check", error))?;
    if !stored {
        return Err(enrollment_changed());
    }
    Ok(())
}

pub async fn run(state: &AppState, server_ids: Vec<i32>) -> Result<AdvancedRunResponse, Status> {
    run_with(state, server_ids, probe).await
}

async fn run_with(
    state: &AppState,
    server_ids: Vec<i32>,
    probe: impl AsyncFn(SocketAddrV4) -> CheckResult,
) -> Result<AdvancedRunResponse, Status> {
    let _run = state
        .advanced
        .run_lock
        .try_lock()
        .map_err(|_| Status::resource_exhausted("Advanced checks are already running"))?;
    let (targets, mut failures) = run_targets(state, server_ids).await?;
    for target in targets {
        if let Err(error) = run_target(&state.db, &target, &probe).await {
            failures.push(AdvancedRunFailure {
                server_id: target.server_id,
                message: error.message().into(),
            });
        }
    }
    failures.sort_unstable_by_key(|failure| failure.server_id);
    Ok(AdvancedRunResponse {
        queue: Some(list(state).await?),
        failures,
    })
}

async fn run_target(
    db: &DatabaseWrapper,
    target: &RunTarget,
    probe: &impl AsyncFn(SocketAddrV4) -> CheckResult,
) -> Result<(), Status> {
    let still_enrolled = diesel::select(exists(advanced_queue::table.find(target.enrollment_id)))
        .get_result::<bool>(&mut conn(db).await?)
        .await
        .map_err(|error| db_err("confirm Advanced enrollment", error))?;
    if !still_enrolled {
        return Err(enrollment_changed());
    }
    store_check(db, target, probe(target.addr).await).await
}

pub async fn list_players(
    db: &DatabaseWrapper,
    server_id: i32,
) -> Result<AdvancedPlayerList, Status> {
    let mut conn = conn(db).await?;
    let rows = conn
        .transaction::<_, diesel::result::Error, _>(async |conn| {
            advanced_queue::table
                .filter(advanced_queue::server_id.eq(server_id))
                .select(advanced_queue::id)
                .first::<i64>(conn)
                .await?;
            players::table
                .filter(players::server_id.eq(server_id))
                .select((
                    PlayerModel::as_select(),
                    players::manual_permission_level,
                    players::observed_permission_level,
                    players::observed_at,
                ))
                .order((
                    players::observed_at.desc(),
                    players::manual_permission_level.is_not_null().desc(),
                    players::last_seen_at.desc(),
                    players::id.desc(),
                ))
                .limit(MAX_SERVER_PLAYERS)
                .load::<(PlayerModel, Option<i32>, Option<i32>, Option<i64>)>(conn)
                .await
        })
        .await
        .map_err(|error| match error {
            diesel::result::Error::NotFound => {
                Status::not_found("server is not in the Advanced queue")
            }
            _ => db_err("list Advanced players", error),
        })?;

    Ok(AdvancedPlayerList {
        players: rows
            .into_iter()
            .map(|(player, manual, observed, observed_at)| AdvancedPlayer {
                player: Some(player_info(player)),
                manual_permission_level: manual.map(|level| level as u32),
                observed_permission_level: observed.map(|level| level as u32),
                observed_at: observed_at.map(timestamp),
                effective_permission_level: manual.or(observed).map(|level| level as u32),
            })
            .collect(),
    })
}

pub async fn set_permission(
    db: &DatabaseWrapper,
    body: AdvancedPermissionRequest,
) -> Result<(), Status> {
    let manual = match body.manual_permission_level {
        Some(level @ 0..=4) => Some(level as i32),
        None => None,
        _ => {
            return Err(Status::invalid_argument(
                "permission level must be between 0 and 4",
            ));
        }
    };
    let enrollment = advanced_queue::table.filter(advanced_queue::server_id.eq(body.server_id));
    let affected = diesel::update(players::table.find(body.player_id))
        .filter(players::server_id.eq(body.server_id))
        .filter(exists(enrollment))
        .set(players::manual_permission_level.eq(manual))
        .execute(&mut conn(db).await?)
        .await
        .map_err(|error| db_err("set Advanced player permission", error))?;
    require_affected(affected, "player in the Advanced queue for this server")
}

#[cfg(test)]
mod tests;
