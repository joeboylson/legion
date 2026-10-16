//! The SQLite store against the behavior every store adapter must show.

use std::path::Path;

use legion_store::{testing::the_record_is_read_on_after_a_reopen, Store};
use legion_store_sqlite::SqliteStore;

const IN_MEMORY_DATABASE: &str = ":memory:";

legion_store::store_behavior_tests!(SqliteStore::open(Path::new(IN_MEMORY_DATABASE)).unwrap());

#[test]
fn the_record_is_read_on_after_a_reopen_of_its_file() {
    let database = std::env::temp_dir().join(format!("legion-sqlite-record-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&database);
    let store = SqliteStore::open(&database).unwrap();
    the_record_is_read_on_after_a_reopen(&store, || Box::new(SqliteStore::open(&database).unwrap()) as Box<dyn Store>);
    drop(store);
    std::fs::remove_file(&database).unwrap();
}
