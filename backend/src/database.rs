use std::time::Duration;

use diesel_async::{
    AsyncPgConnection,
    pooled_connection::{
        AsyncDieselConnectionManager,
        deadpool::{Object, Pool},
    },
};

const MAX_POOL_SIZE: usize = 16;

const GET_TIMEOUT: Duration = Duration::from_secs(5);

pub type PooledConn = Object<AsyncPgConnection>;

pub struct DatabaseWrapper {
    pub pool: Pool<AsyncPgConnection>,
}

impl DatabaseWrapper {
    pub fn establish(database_url: &str) -> Self {
        let config = AsyncDieselConnectionManager::<AsyncPgConnection>::new(database_url);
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
