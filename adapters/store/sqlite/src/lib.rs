//! The SQLite store adapter. Log entries are only ever added; the database
//! itself refuses to change or delete one.

mod schema;
mod sqlite_store;
mod store_migration;
mod store_split;

pub use sqlite_store::SqliteStore;
pub use store_split::split_by_deployment;
