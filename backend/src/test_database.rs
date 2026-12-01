use diesel::{Connection, PgConnection, connection::SimpleConnection};
use reqwest::Url;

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
        let mut admin_url =
            Url::parse(&url).expect("TEST_DATABASE_URL must be a PostgreSQL connection URL");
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
