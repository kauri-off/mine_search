use std::time::Duration;

use diesel::{
    Connection, SqliteConnection, connection::SimpleConnection, result::ConnectionError,
    sql_types::Text,
};
use diesel_async::{
    pooled_connection::{
        AsyncDieselConnectionManager, ManagerConfig,
        deadpool::{Object, Pool},
    },
    sync_connection_wrapper::SyncConnectionWrapper,
};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");
const MAX_POOL_SIZE: usize = 8;
const GET_TIMEOUT: Duration = Duration::from_secs(5);

pub type SqliteDb = SyncConnectionWrapper<SqliteConnection>;
pub type PooledConn = Object<SqliteDb>;

pub struct DatabaseWrapper {
    pub(crate) pool: Pool<SqliteDb>,
}

impl DatabaseWrapper {
    pub fn open_connection(path: &str) -> diesel::ConnectionResult<SqliteConnection> {
        let mut conn = SqliteConnection::establish(path)?;
        conn.batch_execute(
            "PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;",
        )
        .map_err(ConnectionError::CouldntSetupConfiguration)?;
        conn.register_sql_function::<Text, Text, String, String, _>(
            "unicode_lower",
            true,
            |value| value.chars().flat_map(char::to_lowercase).collect(),
        )
        .map_err(ConnectionError::CouldntSetupConfiguration)?;
        Ok(conn)
    }

    pub fn migrate(path: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut conn = Self::open_connection(path)?;
        conn.batch_execute("PRAGMA journal_mode = WAL;")?;
        conn.run_pending_migrations(MIGRATIONS)?;
        Ok(())
    }

    pub fn establish(path: &str) -> Self {
        let mut config = ManagerConfig::default();
        config.custom_setup = Box::new(|path| {
            let path = path.to_owned();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || Self::open_connection(&path))
                    .await
                    .map_err(|error| ConnectionError::BadConnection(error.to_string()))?
                    .map(SqliteDb::new)
            })
        });
        let config = AsyncDieselConnectionManager::new_with_config(path, config);
        let pool = Pool::builder(config)
            .max_size(MAX_POOL_SIZE)
            .build()
            .expect("Failed to build DB connection pool");
        Self { pool }
    }

    // See docs/adr/0002-deployment-boundaries-and-grpc-transport.md#database-and-stack-updates
    pub async fn conn(&self) -> Result<PooledConn, Box<dyn std::error::Error + Send + Sync>> {
        match tokio::time::timeout(GET_TIMEOUT, self.pool.get()).await {
            Ok(Ok(conn)) => Ok(conn),
            Ok(Err(e)) => Err(Box::new(e)),
            Err(_) => Err("timed out acquiring database connection".into()),
        }
    }
}
