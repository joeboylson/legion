//! The Postgres store adapter. Every store shares one schema, each keeping
//! its own deployments; log entries are only ever added, and the database
//! itself refuses to change or delete one.

mod connection_runtime;
mod postgres_database;
mod postgres_store;
mod schema;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tls;

pub use postgres_database::PostgresDatabase;
pub use postgres_store::PostgresStore;
pub use schema::LEGION_SCHEMA;
