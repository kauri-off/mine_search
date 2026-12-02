use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    prelude::*,
    serialize::{self, IsNull, Output, ToSql},
    sql_types::Text,
    sqlite::{Sqlite, SqliteValue},
};

#[derive(AsExpression, FromSqlRow, Debug)]
#[diesel(sql_type = Text)]
pub enum PlayerStatus {
    None,
    Regular,
    Admin,
}

impl ToSql<Text, Sqlite> for PlayerStatus {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(match self {
            Self::None => "none",
            Self::Regular => "regular",
            Self::Admin => "admin",
        });
        Ok(IsNull::No)
    }
}

impl FromSql<Text, Sqlite> for PlayerStatus {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        match <String as FromSql<Text, Sqlite>>::from_sql(value)?.as_str() {
            "none" => Ok(Self::None),
            "regular" => Ok(Self::Regular),
            "admin" => Ok(Self::Admin),
            status => Err(format!("invalid PlayerStatus: {status}").into()),
        }
    }
}

#[derive(Queryable, Selectable, Identifiable)]
#[diesel(table_name = crate::schema::players)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct PlayerModel {
    pub id: i32,
    pub server_id: i32,
    pub name: String,
    pub status: PlayerStatus,
    pub last_seen_at: i64,
}

#[derive(Insertable, AsChangeset)]
#[diesel(table_name = crate::schema::players)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct PlayerUpdate<'a> {
    pub status: &'a PlayerStatus,
}
