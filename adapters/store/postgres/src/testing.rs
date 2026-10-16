//! Throwaway schemas on a real test database. Each test gets its own,
//! uniquely named, and it's dropped with the test's database connection,
//! even when the test fails. Without a test database the tests skip, so
//! `cargo test` still passes offline.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Once,
    },
};

use crate::{PostgresDatabase, PostgresStore};

/// Names a file holding the test database's connection string.
pub const TEST_CONNECTION_FILE_VARIABLE: &str = "LEGION_TEST_POSTGRES_URL_FILE";
/// Every throwaway schema's name starts with this, so leftovers are easy to find.
pub const TEST_SCHEMA_PREFIX: &str = "legion_test_";
/// The store the behavior suite works in.
const BEHAVIOR_STORE_NAME: &str = "behavior";
/// A pooled test database (Supabase's pooler) refuses connections past its
/// pool size, which tests running at once reach; they wait for a free one.
const POOL_FULL_ERROR: &str = "max clients reached";
const POOL_FULL_RETRY_GAP: std::time::Duration = std::time::Duration::from_millis(250);
const POOL_FULL_RETRY_LIMIT: u32 = 240;

/// None when no test database is set, with a note saying so once per test
/// binary. Written past the test harness, which would otherwise hide it.
pub fn test_connection_file() -> Option<PathBuf> {
    static SKIP_NOTE: Once = Once::new();
    let Some(path) = std::env::var_os(TEST_CONNECTION_FILE_VARIABLE) else {
        SKIP_NOTE.call_once(|| {
            let note = format!("note: Postgres tests skipped; set {TEST_CONNECTION_FILE_VARIABLE} to a file holding a test database's connection string to run them\n");
            let _ = std::io::stderr().write_all(note.as_bytes());
        });
        return None;
    };
    Some(PathBuf::from(path))
}

/// Unique across processes and across tests running at once in one.
pub fn unique_test_schema_name() -> String {
    static MADE_COUNT: AtomicU64 = AtomicU64::new(0);
    let made_number = MADE_COUNT.fetch_add(1, Ordering::Relaxed);
    let nanos_since_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_nanos()).unwrap_or_default();
    format!("{TEST_SCHEMA_PREFIX}{}_{nanos_since_epoch}_{made_number}", std::process::id())
}

/// The test database with `schema` set up in it, dropped with the last handle.
pub fn throwaway_database(connection_file: &Path, schema: &str) -> Arc<PostgresDatabase> {
    let connection_url = std::fs::read_to_string(connection_file).unwrap_or_else(|error| panic!("can't read {}: {error}", connection_file.display()));
    let connect = || PostgresDatabase::connect(connection_url.trim(), schema);
    let is_pool_full = |connected: &Result<PostgresDatabase, String>| connected.as_ref().is_err_and(|error| error.contains(POOL_FULL_ERROR));
    let first_connected = (0..POOL_FULL_RETRY_LIMIT)
        .map(|attempt| {
            if attempt > 0 {
                std::thread::sleep(POOL_FULL_RETRY_GAP);
            }
            connect()
        })
        .find(|connected| !is_pool_full(connected));
    let database = first_connected
        .unwrap_or_else(|| Err(format!("the pool stayed full for {POOL_FULL_RETRY_LIMIT} tries")))
        .unwrap_or_else(|error| panic!("can't open the test database: {error}"));
    Arc::new(database.dropping_schema_on_close())
}

/// An empty store in a fresh throwaway schema, or None when no test database is set.
pub fn fresh_test_store() -> Option<PostgresStore> {
    let connection_file = test_connection_file()?;
    let database = throwaway_database(&connection_file, &unique_test_schema_name());
    Some(PostgresStore::open(database, BEHAVIOR_STORE_NAME))
}
