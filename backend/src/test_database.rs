use diesel::{Connection, PgConnection, connection::SimpleConnection};
use url::Url;

use crate::auth;

pub(crate) struct TestDatabase {
    admin_url: Url,
    name: String,
    url: Url,
}

impl TestDatabase {
    fn connect_to(url: &Url) -> Result<PgConnection, Box<dyn std::error::Error>> {
        let mut conn = PgConnection::establish(url.as_str())?;
        conn.batch_execute("SET statement_timeout = '10s'")?;
        Ok(conn)
    }

    pub(crate) fn create() -> Self {
        let url = std::env::var("TEST_DATABASE_URL")
            .expect("set TEST_DATABASE_URL to a disposable PostgreSQL URL with permission to create databases");
        let url = Url::parse(&url).expect("TEST_DATABASE_URL must be a PostgreSQL connection URL");
        Self::create_on(url)
    }

    fn create_on(mut admin_url: Url) -> Self {
        admin_url
            .query_pairs_mut()
            .append_pair("connect_timeout", "5");
        let name = format!(
            "runtime_{}",
            auth::generate_random_string(20).to_ascii_lowercase()
        );
        Self::connect_to(&admin_url)
            .expect("connect to disposable PostgreSQL")
            .batch_execute(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .expect("create isolated runtime test database");
        let mut url = admin_url.clone();
        url.set_path(&name);
        let query = admin_url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|pair| !pair.is_empty())
            .zip(admin_url.query_pairs())
            .filter_map(|(raw, (key, _))| (key != "dbname").then_some(raw))
            .collect::<Vec<_>>()
            .join("&");
        url.set_query(Some(&query));
        Self {
            admin_url,
            name,
            url,
        }
    }

    pub(crate) fn connect(&self) -> PgConnection {
        Self::connect_to(&self.url).expect("connect to isolated runtime test database")
    }

    pub(crate) fn url(&self) -> &str {
        self.url.as_str()
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let result = Self::connect_to(&self.admin_url).and_then(|mut conn| {
            conn.batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
                .map_err(Into::into)
        });
        if let Err(error) = result {
            if std::thread::panicking() {
                eprintln!(
                    "failed to drop runtime test database {}: {error}",
                    self.name
                );
            } else {
                panic!(
                    "failed to drop runtime test database {}: {error}",
                    self.name
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use diesel::{
        RunQueryDsl,
        dsl::{select, sql},
        sql_types::Text,
    };

    use super::*;

    #[test]
    #[ignore = "requires disposable PostgreSQL via TEST_DATABASE_URL"]
    fn runtime_test_database_ignores_dbname_override_for_test_connection() {
        let admin = TestDatabase::create();
        let mut url = admin.url.clone();
        let query = format!(
            "{}&%64bname={}&dbname={}&options=-c%20search_path%3Dpublic",
            url.query().unwrap(),
            admin.name,
            admin.name
        );
        url.set_path("missing_database");
        url.set_query(Some(&query));
        let database = TestDatabase::create_on(url);

        let actual: String = select(sql::<Text>("current_database()"))
            .get_result(&mut database.connect())
            .unwrap();
        assert_eq!(actual, database.name);
        assert!(
            database
                .url
                .query()
                .unwrap()
                .contains("options=-c%20search_path%3Dpublic")
        );
        assert!(
            database
                .url
                .query_pairs()
                .any(|(key, _)| key == "connect_timeout")
        );
        database
            .connect()
            .batch_execute("CREATE TABLE fixture (id integer)")
            .unwrap();
        let admin_fixture: Option<String> = select(sql::<diesel::sql_types::Nullable<Text>>(
            "to_regclass('fixture')::text",
        ))
        .get_result(&mut admin.connect())
        .unwrap();
        assert_eq!(admin_fixture, None);
    }
}
