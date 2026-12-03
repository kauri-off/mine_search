use proto::worker::{
    DiscoveryFilter as PbDiscoveryFilter, ServerExtra, ServerFilter as PbFilter, ServerReport,
    WorkerConfig as PbConfig,
};

use crate::{engine::RuntimeConfig, report::ScanReport};

pub(crate) fn filter_to_proto(f: &crate::config::ServerFilter) -> PbFilter {
    PbFilter {
        online: f.online,
        licensed: f.licensed,
        checked: f.checked,
        crashed: f.crashed,
        requires_mods: f.requires_mods,
        has_players: f.has_players,
        has_none_players: f.has_none_players,
        join_status: f.join_status.clone(),
        query: f.query.clone(),
    }
}

pub(crate) fn discovery_filter_to_proto(f: &crate::config::DiscoveryFilter) -> PbDiscoveryFilter {
    PbDiscoveryFilter {
        licensed: f.licensed,
        requires_mods: f.requires_mods,
        has_players: f.has_players,
    }
}

pub(super) fn runtime_to_proto(c: &RuntimeConfig) -> PbConfig {
    PbConfig {
        threads: c.threads,
        search_module: c.search_module,
        update_module: c.update_module,
        update_with_connection: c.update_with_connection,
        update_interval_secs: c.update_interval_secs,
        update_concurrency: c.update_concurrency,
        update_filter: Some(c.update_filter.clone()),
        search_filter: Some(c.search_filter),
    }
}

pub(super) fn proto_to_runtime(c: &PbConfig) -> RuntimeConfig {
    RuntimeConfig {
        threads: c.threads,
        search_module: c.search_module,
        update_module: c.update_module,
        update_with_connection: c.update_with_connection,
        update_interval_secs: c.update_interval_secs,
        update_concurrency: c.update_concurrency,
        update_filter: c.update_filter.clone().unwrap_or_default(),
        search_filter: c.search_filter.unwrap_or_default(),
    }
    .normalized()
}

pub(super) fn report_to_proto(report: ScanReport) -> ServerReport {
    ServerReport {
        ip: report.ip,
        port: report.port,
        version_name: report.version_name,
        protocol: report.protocol,
        description_json: report.description.to_string(),
        players_online: report.players_online,
        players_max: report.players_max,
        player_names: report.player_names,
        requires_mods: report.requires_mods,
        loader_evidence: Some(report.loader_evidence as i32),
        favicon: report.favicon,
        ping: report.ping,
        extra: report.extra.map(|e| ServerExtra {
            is_online_mode: e.is_online_mode,
            disconnect_reason_json: e.disconnect_reason.map(|v| v.to_string()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ServerFilter, WorkerConfig};
    use crate::engine::{MAX_THREADS, MAX_UPDATE_CONCURRENCY};

    fn file_config() -> WorkerConfig {
        WorkerConfig {
            threads: 42,
            search_module: true,
            update_module: true,
            update_with_connection: true,
            update_interval_secs: 300,
            update_concurrency: 25,
            update_filter: ServerFilter {
                licensed: Some(true),
                ..ServerFilter::default()
            },
            search_filter: Default::default(),
            log_level: None,
            exclude: vec![],
            exclude_file: None,
            backend_url: Some("http://backend:50051".into()),
            token: Some("secret".into()),
            id: Some("worker-1".into()),
            name: Some("Alpha".into()),
            tls_ca: None,
            insecure: None,
        }
    }

    #[test]
    fn update_with_connection_is_a_runtime_change() {
        let mut a = runtime_to_proto(&RuntimeConfig::from(&file_config()));
        a.update_with_connection = false;
        let mut b = a.clone();
        b.update_with_connection = true;
        assert_ne!(proto_to_runtime(&a), proto_to_runtime(&b));
    }

    #[test]
    fn register_echo_is_a_noop_for_unchanged_config() {
        let from_file = RuntimeConfig::from(&file_config());
        assert_eq!(from_file, proto_to_runtime(&runtime_to_proto(&from_file)));
    }

    #[test]
    fn file_and_backend_values_are_clamped_alike() {
        let mut cfg = file_config();
        cfg.threads = i32::MAX;
        cfg.update_concurrency = u32::MAX;
        let from_file = RuntimeConfig::from(&cfg);
        assert_eq!(from_file.threads, MAX_THREADS);
        assert_eq!(from_file.update_concurrency, MAX_UPDATE_CONCURRENCY);

        let pb = PbConfig {
            threads: i32::MAX,
            update_concurrency: u32::MAX,
            ..Default::default()
        };
        assert_eq!(proto_to_runtime(&pb).threads, MAX_THREADS);
    }

    #[test]
    fn report_conversion_serialises_json_fields() {
        let proto = report_to_proto(ScanReport {
            ip: "8.8.8.8".into(),
            port: 25565,
            version_name: "1.20".into(),
            protocol: 765,
            description: serde_json::json!({ "text": "hi" }),
            players_online: 1,
            players_max: 2,
            player_names: vec!["a".into()],
            requires_mods: false,
            loader_evidence: proto::worker::LoaderEvidence::None,
            favicon: None,
            ping: Some(3),
            extra: Some(crate::report::ScanExtra {
                is_online_mode: false,
                disconnect_reason: Some(serde_json::json!("no")),
            }),
        });
        assert_eq!(proto.description_json, r#"{"text":"hi"}"#);
        assert_eq!(
            proto.extra.unwrap().disconnect_reason_json.as_deref(),
            Some("\"no\"")
        );
    }
}
