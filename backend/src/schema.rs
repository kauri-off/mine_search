diesel::table! {
    icons (id) {
        id -> BigInt,
        digest -> Binary,
        favicon -> Text,
    }
}

diesel::table! {
    player_count_snapshots (server_id, recorded_at) {
        server_id -> Integer,
        players_online -> Integer,
        players_max -> Integer,
        recorded_at -> BigInt,
    }
}

diesel::table! {
    players (id) {
        id -> Integer,
        server_id -> Integer,
        name -> Text,
        status -> Text,
        last_seen_at -> BigInt,
    }
}

diesel::table! {
    processed_results (result_id) {
        result_id -> Text,
        processed_at -> BigInt,
    }
}

diesel::table! {
    server_probe_checks (id) {
        id -> BigInt,
        server_id -> Integer,
        started_at -> BigInt,
        checked_at -> BigInt,
        version_name -> Nullable<Text>,
        protocol -> Nullable<Integer>,
        known_profile -> Integer,
        fresh_profile -> Integer,
        whitelist_evidence -> Integer,
        vanilla_entry -> Integer,
        entry_strength -> Integer,
    }
}

diesel::table! {
    server_probe_profiles (server_id, name) {
        server_id -> Integer,
        name -> Text,
        started_at -> BigInt,
        observed_at -> BigInt,
        permission_level -> Nullable<Integer>,
    }
}

diesel::table! {
    servers (id) {
        id -> Integer,
        ip -> Text,
        port -> Integer,
        version_name -> Text,
        protocol -> Integer,
        description -> Text,
        is_online_mode -> Bool,
        is_checked -> Bool,
        is_crashed -> Bool,
        is_online -> Bool,
        created_at -> BigInt,
        updated_at -> BigInt,
        disconnect_reason -> Nullable<Text>,
        requires_mods -> Bool,
        icon_id -> Nullable<BigInt>,
        ping -> Nullable<BigInt>,
        motd -> Text,
        join_status -> Text,
        players_online -> Integer,
        players_max -> Integer,
        loader_evidence -> Nullable<Integer>,
        address_revision -> BigInt,
    }
}

diesel::table! {
    worker_desired_settings (worker_id) {
        worker_id -> Binary,
        desired_name -> Nullable<Binary>,
        desired_config -> Nullable<Binary>,
    }
}

diesel::joinable!(player_count_snapshots -> servers (server_id));
diesel::joinable!(players -> servers (server_id));
diesel::joinable!(server_probe_checks -> servers (server_id));
diesel::joinable!(server_probe_profiles -> servers (server_id));
diesel::joinable!(servers -> icons (icon_id));

diesel::allow_tables_to_appear_in_same_query!(
    icons,
    player_count_snapshots,
    players,
    processed_results,
    server_probe_checks,
    server_probe_profiles,
    servers,
    worker_desired_settings,
);
