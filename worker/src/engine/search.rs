use std::{
    net::IpAddr,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use rand::{SeedableRng, rngs::SysRng};
use rand_chacha::ChaCha8Rng;
use tokio::{net::TcpStream, sync::watch, task::JoinSet, time::timeout};
use tracing::{debug, error, info};
use worker::generate_random_ip;

use super::{Engine, RuntimeConfig};
use crate::report::{PROBE_BUDGET, ScanReport, check_server, is_local_error, probe};

const SEARCH_PORT: u16 = 25565;
const LOCAL_ERROR_BACKOFF: Duration = Duration::from_secs(1);
const EXCLUDED_BACKOFF: Duration = Duration::from_millis(10);
const RESPAWN_DELAY: Duration = Duration::from_secs(1);

fn pool_size(cfg: &RuntimeConfig) -> i32 {
    if cfg.search_module {
        cfg.threads.max(0)
    } else {
        0
    }
}

pub(super) async fn supervisor(engine: Arc<Engine>) {
    let mut cfg_rx = engine.cfg_tx.subscribe();
    loop {
        let size = pool_size(&cfg_rx.borrow_and_update());
        let mut set = JoinSet::new();
        for _ in 0..size {
            set.spawn(search_thread(engine.clone(), engine.pause_tx.subscribe()));
        }
        if size > 0 {
            info!("search: {size} threads running");
        }

        loop {
            tokio::select! {
                res = cfg_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    if pool_size(&cfg_rx.borrow_and_update()) != size {
                        break;
                    }
                }
                Some(res) = set.join_next(), if !set.is_empty() => {
                    error!("search thread exited unexpectedly: {res:?}; respawning");
                    tokio::time::sleep(RESPAWN_DELAY).await;
                    set.spawn(search_thread(engine.clone(), engine.pause_tx.subscribe()));
                }
            }
        }

        set.abort_all();
        while set.join_next().await.is_some() {}
        info!("search: reconfiguring");
    }
}

async fn search_thread(engine: Arc<Engine>, mut pause_rx: watch::Receiver<bool>) {
    let mut rng = match ChaCha8Rng::try_from_rng(&mut SysRng) {
        Ok(rng) => rng,
        Err(e) => {
            error!("could not seed search RNG: {e}");
            return;
        }
    };

    loop {
        if *pause_rx.borrow() {
            if pause_rx.changed().await.is_err() {
                return;
            }
            continue;
        }

        let addr = generate_random_ip(&mut rng);
        if engine.excludes(addr) {
            tokio::time::sleep(EXCLUDED_BACKOFF).await;
            continue;
        }
        let ip = IpAddr::V4(addr).to_string();
        engine.ips_scanned.fetch_add(1, Ordering::Relaxed);

        match check_server(&ip, SEARCH_PORT).await {
            Ok(stream) => discover(&engine, ip, stream).await,
            // These fail without ever yielding, so retrying at once would pin the runtime.
            Err(e) if is_local_error(&e) => {
                engine.note_probe_error(&e);
                tokio::time::sleep(LOCAL_ERROR_BACKOFF).await;
            }
            Err(_) => tokio::task::yield_now().await,
        }
    }
}

async fn discover(engine: &Engine, ip: String, stream: TcpStream) {
    let _guard = engine.track_probe();
    debug!("Potential server found at {}:{}", ip, SEARCH_PORT);
    // Only the probe is time-boxed; cancelling the sink could drop a finished result.
    let probed = timeout(
        PROBE_BUDGET,
        probe(&ip, SEARCH_PORT, Some(stream), true, true),
    )
    .await;
    let report = match probed {
        Ok(Ok(report)) => report,
        Ok(Err(e)) => {
            engine.note_probe_error(&e);
            debug!("Failed to process {}:{} | {}", ip, SEARCH_PORT, e);
            return;
        }
        Err(_) => {
            engine.stats.probe_failures.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };

    if !accept_discovery(&report, &engine.config().search_filter) {
        debug!("Discovery {}:{} filtered out", ip, SEARCH_PORT);
        return;
    }
    engine.servers_found.fetch_add(1, Ordering::Relaxed);
    info!(
        target: "server_found",
        ip = %report.ip,
        port = report.port,
        version = %report.version_name,
        online = report.players_online,
        max = report.players_max,
        "New server detected"
    );
    engine.sink.discovered(report).await;
}

fn accept_discovery(report: &ScanReport, f: &proto::worker::DiscoveryFilter) -> bool {
    let online_mode = report.extra.as_ref().is_some_and(|e| e.is_online_mode);
    f.licensed.is_none_or(|want| online_mode == want)
        && f.requires_mods
            .is_none_or(|want| report.requires_mods == want)
        && f.has_players
            .is_none_or(|want| (report.players_online > 0) == want)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::ScanExtra;
    use proto::worker::DiscoveryFilter;
    use serde_json::Value;

    fn report(online_mode: Option<bool>, players: i32, mods: bool) -> ScanReport {
        ScanReport {
            ip: "8.8.8.8".into(),
            port: 25565,
            version_name: "1.20".into(),
            protocol: 765,
            description: Value::Null,
            players_online: players,
            players_max: 20,
            player_names: vec![],
            requires_mods: mods,
            favicon: None,
            ping: None,
            extra: online_mode.map(|is_online_mode| ScanExtra {
                is_online_mode,
                disconnect_reason: None,
            }),
        }
    }

    #[test]
    fn unset_filter_accepts_anything() {
        assert!(accept_discovery(
            &report(None, 0, true),
            &DiscoveryFilter::default()
        ));
    }

    #[test]
    fn each_filter_field_is_honoured() {
        let licensed = DiscoveryFilter {
            licensed: Some(true),
            ..Default::default()
        };
        assert!(accept_discovery(&report(Some(true), 0, false), &licensed));
        assert!(!accept_discovery(&report(Some(false), 0, false), &licensed));
        assert!(!accept_discovery(&report(None, 0, false), &licensed));

        let mods = DiscoveryFilter {
            requires_mods: Some(false),
            ..Default::default()
        };
        assert!(!accept_discovery(&report(None, 0, true), &mods));

        let players = DiscoveryFilter {
            has_players: Some(true),
            ..Default::default()
        };
        assert!(accept_discovery(&report(None, 3, false), &players));
        assert!(!accept_discovery(&report(None, 0, false), &players));
    }

    #[test]
    fn pool_is_empty_when_search_is_disabled() {
        let mut cfg = super::super::tests::rc(false, 8);
        assert_eq!(pool_size(&cfg), 0);
        cfg.search_module = true;
        assert_eq!(pool_size(&cfg), 8);
        cfg.threads = -1;
        assert_eq!(pool_size(&cfg), 0);
    }
}
