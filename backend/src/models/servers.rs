use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    prelude::*,
    serialize::{self, IsNull, Output, ToSql},
    sql_types::Text,
    sqlite::{Sqlite, SqliteValue},
};

// See docs/adr/0003-catalog-api-contract.md#operator-classifications
#[derive(AsExpression, FromSqlRow, Debug, Clone, Copy, PartialEq, Eq)]
#[diesel(sql_type = Text)]
pub enum JoinStatus {
    Undetermined,
    Spoofable,
    Whitelist,
    Password,
    Modded,
    Broken,
}

impl ToSql<Text, Sqlite> for JoinStatus {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(match self {
            Self::Undetermined => "undetermined",
            Self::Spoofable => "spoofable",
            Self::Whitelist => "whitelist",
            Self::Password => "password",
            Self::Modded => "modded",
            Self::Broken => "broken",
        });
        Ok(IsNull::No)
    }
}

impl FromSql<Text, Sqlite> for JoinStatus {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        match <String as FromSql<Text, Sqlite>>::from_sql(value)?.as_str() {
            "undetermined" => Ok(Self::Undetermined),
            "spoofable" => Ok(Self::Spoofable),
            "whitelist" => Ok(Self::Whitelist),
            "password" => Ok(Self::Password),
            "modded" => Ok(Self::Modded),
            "broken" => Ok(Self::Broken),
            status => Err(format!("invalid JoinStatus: {status}").into()),
        }
    }
}

#[derive(Queryable, Selectable, Identifiable)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ServerModel {
    pub id: i32,
    pub ip: String,
    pub port: i32,
    pub version_name: String,
    pub protocol: i32,
    pub description: String,
    pub is_online_mode: bool,
    pub disconnect_reason: Option<String>,
    pub is_checked: bool,
    pub join_status: JoinStatus,
    pub is_crashed: bool,
    pub is_online: bool,
    pub requires_mods: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub icon_id: Option<i64>,
    pub ping: Option<i64>,
    pub players_online: i32,
    pub players_max: i32,
}

#[derive(Queryable, Selectable, Identifiable, Clone)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ServerModelMini {
    pub id: i32,
    pub ip: String,
    pub port: i32,
    pub is_online_mode: bool,
}

#[derive(Insertable)]
#[diesel(table_name = crate::schema::servers, treat_none_as_default_value = false)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ServerInsert<'a> {
    pub ip: &'a str,
    pub created_at: i64,
    pub updated_at: i64,
    pub port: i32,
    pub version_name: &'a str,
    pub protocol: i32,
    // See docs/adr/0003-catalog-api-contract.md#filtering-sorting-and-export
    pub description: &'a str,
    pub motd: &'a str,
    pub is_online_mode: bool,
    pub disconnect_reason: Option<String>,
    pub requires_mods: bool,
    pub icon_id: Option<i64>,
    pub ping: Option<i64>,
    pub players_online: i32,
    pub players_max: i32,
}

#[derive(AsChangeset)]
#[diesel(table_name = crate::schema::servers, treat_none_as_null = true)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ServerUpdate<'a> {
    pub version_name: &'a str,
    pub protocol: i32,
    pub description: &'a str,
    pub motd: &'a str,
    pub updated_at: i64,
    pub is_online: bool,
    pub requires_mods: bool,
    pub icon_id: Option<i64>,
    pub ping: Option<i64>,
    pub players_online: i32,
    pub players_max: i32,
}

#[derive(AsChangeset)]
#[diesel(table_name = crate::schema::servers)]
#[diesel(treat_none_as_null = true)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ServerExtraUpdate {
    pub is_online_mode: bool,
    pub disconnect_reason: Option<String>,
}
