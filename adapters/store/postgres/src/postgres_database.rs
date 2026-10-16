//! One connection to a Postgres database, shared by every store kept in it.

use std::{sync::Mutex, time::Duration};

use legion_proto::LEGION;
use tokio_postgres::{config::SslMode, types::ToSql, Client, Config, Row};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::{
    connection_runtime::{wait_for, ConnectionRuntime},
    schema::{checked_schema_name, SCHEMA, SCHEMA_VERSION},
    tls::tls_connector,
};

/// Long enough for a far-away host, short enough that a dead one doesn't hang legiond.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) type QueryParameters<'a> = [&'a (dyn ToSql + Sync)];

pub struct PostgresDatabase {
    config: Config,
    tls: MakeRustlsConnect,
    schema: String,
    client: Mutex<Client>,
    runtime: ConnectionRuntime,
    is_schema_dropped_on_close: bool,
}

/// The error's own text is only its kind; what went wrong is in its cause.
pub(crate) fn database_error(error: tokio_postgres::Error) -> String {
    match std::error::Error::source(&error) {
        Some(cause) => format!("database: {error}: {cause}"),
        None => format!("database: {error}"),
    }
}

/// A session with its search path on the schema, so queries name tables plainly.
fn open_session(runtime: &ConnectionRuntime, config: &Config, tls: &MakeRustlsConnect, schema: &str) -> Result<Client, String> {
    let (config, tls) = (config.clone(), tls.clone());
    let client = runtime
        .run(async move {
            let (client, connection) = config.connect(tls).await?;
            tokio::spawn(async move {
                if let Err(error) = connection.await {
                    eprintln!("{LEGION}: the postgres connection ended: {error}");
                }
            });
            Ok(client)
        })?
        .map_err(database_error)?;
    wait_for(client.batch_execute(&format!("SET search_path TO {schema}"))).map_err(database_error)?;
    Ok(client)
}

/// Makes the schema and its tables when missing, all at once.
fn set_up_schema(client: &mut Client, schema: &str) -> Result<(), String> {
    let transaction = wait_for(client.transaction()).map_err(database_error)?;
    wait_for(transaction.batch_execute(&format!("CREATE SCHEMA IF NOT EXISTS {schema}"))).map_err(database_error)?;
    wait_for(transaction.batch_execute(SCHEMA)).map_err(database_error)?;
    let stored_version: Option<i32> = wait_for(transaction.query_one("SELECT max(version) FROM schema_version", &[])).map_err(database_error)?.get(0);
    let is_from_a_newer_legion = stored_version.is_some_and(|version| version > SCHEMA_VERSION);
    if is_from_a_newer_legion {
        return Err(format!("postgres schema {schema} is on version {stored_version:?}, newer than this {LEGION}'s {SCHEMA_VERSION}"));
    }
    wait_for(transaction.batch_execute("DELETE FROM schema_version")).map_err(database_error)?;
    wait_for(transaction.execute("INSERT INTO schema_version (version) VALUES ($1)", &[&SCHEMA_VERSION])).map_err(database_error)?;
    wait_for(transaction.commit()).map_err(database_error)
}

impl PostgresDatabase {
    /// Makes the schema and its tables when missing.
    pub fn connect(connection_url: &str, schema: &str) -> Result<PostgresDatabase, String> {
        let schema = checked_schema_name(schema)?.to_string();
        let mut config: Config = connection_url.parse().map_err(|error| format!("postgres connection string: {error}"))?;
        // Never in the clear, whatever the connection string asks.
        config.ssl_mode(SslMode::Require).connect_timeout(CONNECT_TIMEOUT);
        let tls = tls_connector()?;
        let runtime = ConnectionRuntime::start()?;
        let mut client = open_session(&runtime, &config, &tls, &schema)?;
        set_up_schema(&mut client, &schema)?;
        Ok(PostgresDatabase { config, tls, schema, client: Mutex::new(client), runtime, is_schema_dropped_on_close: false })
    }

    /// The names of the stores with a deployment, among those starting with `prefix`.
    pub fn store_names_starting_with(&self, prefix: &str) -> Result<Vec<String>, String> {
        let rows = self.query("SELECT DISTINCT store FROM deployments WHERE starts_with(store, $1) ORDER BY store", &[&prefix])?;
        rows.iter().map(|row| row.try_get(0).map_err(database_error)).collect()
    }

    /// Opens a new session first when the last one was cut off.
    fn with_session<T>(&self, work: impl FnOnce(&mut Client) -> Result<T, String>) -> Result<T, String> {
        let mut client = self.client.lock().map_err(|_| "the postgres connection was left mid-query by a panic".to_string())?;
        if client.is_closed() {
            *client = open_session(&self.runtime, &self.config, &self.tls, &self.schema)?;
        }
        work(&mut client)
    }

    pub(crate) fn query(&self, sql: &str, parameters: &QueryParameters) -> Result<Vec<Row>, String> {
        self.with_session(|client| wait_for(client.query(sql, parameters)).map_err(database_error))
    }

    pub(crate) fn query_optional(&self, sql: &str, parameters: &QueryParameters) -> Result<Option<Row>, String> {
        self.with_session(|client| wait_for(client.query_opt(sql, parameters)).map_err(database_error))
    }

    pub(crate) fn execute(&self, sql: &str, parameters: &QueryParameters) -> Result<(), String> {
        self.with_session(|client| wait_for(client.execute(sql, parameters)).map(|_| ()).map_err(database_error))
    }

    /// How many rows the statement changed.
    pub(crate) fn execute_counting(&self, sql: &str, parameters: &QueryParameters) -> Result<u64, String> {
        self.with_session(|client| wait_for(client.execute(sql, parameters)).map_err(database_error))
    }

    /// Each statement in turn with the same parameters, all or none.
    pub(crate) fn execute_together(&self, statements: &[&str], parameters: &QueryParameters) -> Result<(), String> {
        self.with_session(|client| {
            let transaction = wait_for(client.transaction()).map_err(database_error)?;
            statements.iter().try_for_each(|statement| wait_for(transaction.execute(*statement, parameters)).map(|_| ()).map_err(database_error))?;
            wait_for(transaction.commit()).map_err(database_error)
        })
    }

    /// For a test's own schema, gone with its database even when the test fails.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn dropping_schema_on_close(mut self) -> PostgresDatabase {
        self.is_schema_dropped_on_close = true;
        self
    }
}

impl Drop for PostgresDatabase {
    fn drop(&mut self) {
        if !self.is_schema_dropped_on_close {
            return;
        }
        let dropping = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        if let Err(error) = self.with_session(|client| wait_for(client.batch_execute(&dropping)).map_err(database_error)) {
            eprintln!("{LEGION}: couldn't drop the throwaway schema {}: {error}", self.schema);
        }
    }
}
