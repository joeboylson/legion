//! The SQLite store against the behavior every store adapter must show.

use std::path::Path;

use legion_store_sqlite::SqliteStore;

const IN_MEMORY_DATABASE: &str = ":memory:";

legion_store::store_behavior_tests!(SqliteStore::open(Path::new(IN_MEMORY_DATABASE)).unwrap());
