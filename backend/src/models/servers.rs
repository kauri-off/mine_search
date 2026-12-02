use chrono::Utc;
use diesel::prelude::*;
use serde_json::Value;

// See docs/adr/0003-catalog-api-contract.md#operator-classifications
#[derive(diesel_derive_enum::DbEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[ExistingTypePath = "crate::schema::sql_types::JoinStatus"]
pub enum JoinStatus {
    Undetermined,
    Spoofable,
    Whitelist,
    Password,
    Modded,
    Broken,
}

#[derive(Queryable, Selectable, Identifiable)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ServerModel {
    pub id: i32,
    pub ip: String,
    pub port: i32,
    pub version_name: String,
    pub protocol: i32,
    pub description: Value,
    pub is_online_mode: bool,
    pub disconnect_reason: Option<Value>,
    pub is_checked: bool,
    pub join_status: JoinStatus,
    pub is_crashed: bool,
    pub is_online: bool,
    pub requires_mods: bool,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: chrono::DateTime<Utc>,
    pub favicon: Option<String>,
    pub ping: Option<i64>,
    pub players_online: i16,
    pub players_max: i16,
}

#[derive(Queryable, Selectable, Identifiable, Clone)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ServerModelMini {
    pub id: i32,
    pub ip: String,
    pub port: i32,
    pub is_online_mode: bool,
}

#[derive(Insertable)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ServerInsert<'a> {
    pub ip: &'a str,
    pub port: i32,
    pub version_name: &'a str,
    pub protocol: i32,
    // See docs/adr/0003-catalog-api-contract.md#filtering-sorting-and-export
    pub description: &'a Value,
    pub motd: &'a str,
    pub is_online_mode: bool,
    pub disconnect_reason: Option<Value>,
    pub requires_mods: bool,
    pub favicon: Option<&'a str>,
    pub ping: Option<i64>,
    pub players_online: i16,
    pub players_max: i16,
}

#[derive(Insertable, AsChangeset)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ServerUpdate<'a> {
    pub version_name: &'a str,
    pub protocol: i32,
    pub description: &'a serde_json::Value,
    pub motd: &'a str,
    pub updated_at: chrono::DateTime<Utc>,
    pub is_online: bool,
    pub requires_mods: bool,
    pub favicon: Option<&'a str>,
    pub ping: Option<i64>,
    pub players_online: i16,
    pub players_max: i16,
}

#[derive(AsChangeset)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(treat_none_as_null = true)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ServerExtraUpdate {
    pub is_online_mode: bool,
    pub disconnect_reason: Option<Value>,
}
