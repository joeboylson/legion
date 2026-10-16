//! The `store` machine setting: which adapter keeps this machine's
//! deployments, missions and logs.

use std::path::PathBuf;

use serde::Deserialize;

#[derive(Deserialize, Debug, PartialEq, Default)]
#[serde(tag = "adapter", rename_all = "lowercase", deny_unknown_fields)]
pub enum StoreSetting {
    /// Each deployment in its own SQLite file, in its folder's outside folder.
    #[default]
    Sqlite,
    /// Every deployment in one Postgres database. The connection string is
    /// read from a file so its password stays out of settings.json, and
    /// reaches legiond however it was started, which an environment variable
    /// wouldn't under launchd.
    #[serde(rename_all = "camelCase")]
    Postgres {
        connection_file: PathBuf,
        /// The Postgres schema Legion's tables go in; Legion's own when missing.
        schema: Option<String>,
    },
}
