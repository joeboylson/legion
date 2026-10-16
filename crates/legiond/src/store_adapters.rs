//! Store adapters: where legiond keeps deployments, missions and logs. Every
//! store legiond opens is opened here, so this is where an adapter is picked.

use std::path::Path;

use legion_store::Store;
use legion_store_sqlite::SqliteStore;

use crate::constants::DATABASE_FILE_NAME;

/// A folder's store, in its outside folder.
pub fn open_folder_store(outside_folder: &Path) -> Result<Box<dyn Store + Send>, String> {
    Ok(Box::new(SqliteStore::open(&outside_folder.join(DATABASE_FILE_NAME))?))
}
