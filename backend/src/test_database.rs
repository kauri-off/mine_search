use std::path::PathBuf;

use diesel::SqliteConnection;

use crate::database::DatabaseWrapper;

pub(crate) struct TestDatabase {
    _directory: tempfile::TempDir,
    path: PathBuf,
}

impl TestDatabase {
    pub(crate) fn create() -> Self {
        let directory = tempfile::tempdir().expect("create isolated database directory");
        let path = directory.path().join("catalog.sqlite3");
        let database = Self {
            _directory: directory,
            path,
        };
        DatabaseWrapper::migrate(database.path()).expect("migrate isolated SQLite database");
        database
    }

    pub(crate) fn connect(&self) -> SqliteConnection {
        DatabaseWrapper::open_connection(self.path()).expect("connect to isolated SQLite database")
    }

    pub(crate) fn path(&self) -> &str {
        self.path.to_str().expect("test database path is UTF-8")
    }
}

#[test]
fn runtime_test_databases_are_isolated() {
    use diesel::{RunQueryDsl, connection::SimpleConnection, dsl::sql, select, sql_types::Bool};

    let first = TestDatabase::create();
    let second = TestDatabase::create();
    first
        .connect()
        .batch_execute("CREATE TABLE fixture (id INTEGER)")
        .unwrap();
    let has_fixture = || {
        select(sql::<Bool>(
            "EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'fixture')",
        ))
    };
    assert!(
        has_fixture()
            .get_result::<bool>(&mut first.connect())
            .unwrap()
    );
    assert!(
        !has_fixture()
            .get_result::<bool>(&mut second.connect())
            .unwrap()
    );
}
