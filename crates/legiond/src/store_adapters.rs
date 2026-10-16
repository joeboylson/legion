//! Store adapters: where legiond keeps deployments, missions and logs. Every
//! store legiond opens is opened here, so this is where an adapter is picked,
//! by the machine's `store` setting. Each deployment has its own store. With
//! SQLite that's a file in its own folder under the folder's `deployments/`,
//! and that folder is how the folder knows its deployments. With Postgres
//! it's named for the folder and the deployment, and the folder finds its
//! deployments by the names starting with its own.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use legion_proto::LEGION;
use legion_store::Store;
use legion_store_postgres::{PostgresDatabase, PostgresStore, LEGION_SCHEMA};
use legion_store_sqlite::{split_by_deployment, SqliteStore};

use crate::{
    constants::{DATABASE_FILE_NAME, DEPLOYMENTS_FOLDER_NAME, MACHINE_DATABASE_FILE_NAME, MACHINE_STORE_NAME_PREFIX},
    store_setting::StoreSetting,
};

pub type DeploymentStore = Box<dyn Store + Send>;

/// The adapter the machine's stores are opened with, chosen when legiond starts.
#[derive(Clone)]
pub enum StoreAdapter {
    Sqlite,
    /// The one database every folder's deployments share.
    Postgres(Arc<PostgresDatabase>),
}

pub fn open_store_adapter(setting: &StoreSetting) -> Result<StoreAdapter, String> {
    match setting {
        StoreSetting::Sqlite => Ok(StoreAdapter::Sqlite),
        StoreSetting::Postgres { connection_file, schema } => {
            let connection_url = fs::read_to_string(connection_file).map_err(|error| format!("can't read {}: {error}", connection_file.display()))?;
            let schema = schema.as_deref().unwrap_or(LEGION_SCHEMA);
            let database = PostgresDatabase::connect(connection_url.trim(), schema)?;
            Ok(StoreAdapter::Postgres(Arc::new(database)))
        }
    }
}

fn deployment_folder(outside_folder: &Path, deployment_id: &str) -> PathBuf {
    outside_folder.join(DEPLOYMENTS_FOLDER_NAME).join(deployment_id)
}

fn deployment_database(outside_folder: &Path, deployment_id: &str) -> PathBuf {
    deployment_folder(outside_folder, deployment_id).join(DATABASE_FILE_NAME)
}

/// The start of the store name of each of the folder's deployments: its
/// outside folder's own name, which is made from the folder's name and path.
fn postgres_store_name_prefix(outside_folder: &Path) -> Result<String, String> {
    let folder_key = outside_folder.file_name().ok_or_else(|| format!("{} has no name to name its stores by", outside_folder.display()))?;
    Ok(format!("{}/", folder_key.to_string_lossy()))
}

/// Before each deployment had its own store, a folder's deployments shared
/// one database in its outside folder.
fn split_shared_store(outside_folder: &Path) -> Result<(), String> {
    let shared_database = outside_folder.join(DATABASE_FILE_NAME);
    if !shared_database.exists() {
        return Ok(());
    }
    let set_aside = split_by_deployment(&shared_database, |deployment_id| deployment_database(outside_folder, deployment_id))?;
    eprintln!("{LEGION}d: gave each deployment in {} its own store; the shared one is kept at {}", outside_folder.display(), set_aside.display());
    Ok(())
}

fn open_sqlite_deployment_stores(outside_folder: &Path) -> Result<Vec<(String, DeploymentStore)>, String> {
    split_shared_store(outside_folder)?;
    let deployments_folder = outside_folder.join(DEPLOYMENTS_FOLDER_NAME);
    let Ok(listing) = fs::read_dir(&deployments_folder) else { return Ok(Vec::new()) };
    listing
        .map(|item| item.map_err(|error| format!("can't read {}: {error}", deployments_folder.display())))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .filter(|deployment_id| deployment_database(outside_folder, deployment_id).is_file())
        .map(|deployment_id| open_deployment_store(&StoreAdapter::Sqlite, outside_folder, &deployment_id).map(|store| (deployment_id, store)))
        .collect()
}

fn open_postgres_deployment_stores(database: &Arc<PostgresDatabase>, outside_folder: &Path) -> Result<Vec<(String, DeploymentStore)>, String> {
    let prefix = postgres_store_name_prefix(outside_folder)?;
    let store_names = database.store_names_starting_with(&prefix)?;
    Ok(store_names
        .into_iter()
        .map(|store_name| {
            let deployment_id = store_name[prefix.len()..].to_string();
            let store: DeploymentStore = Box::new(PostgresStore::open(database.clone(), &store_name));
            (deployment_id, store)
        })
        .collect())
}

/// Every deployment's store in the folder, by deployment ID.
pub fn open_deployment_stores(adapter: &StoreAdapter, outside_folder: &Path) -> Result<Vec<(String, DeploymentStore)>, String> {
    match adapter {
        StoreAdapter::Sqlite => open_sqlite_deployment_stores(outside_folder),
        StoreAdapter::Postgres(database) => open_postgres_deployment_stores(database, outside_folder),
    }
}

/// Makes the store when the deployment has none yet.
pub fn open_deployment_store(adapter: &StoreAdapter, outside_folder: &Path, deployment_id: &str) -> Result<DeploymentStore, String> {
    match adapter {
        StoreAdapter::Sqlite => {
            let folder = deployment_folder(outside_folder, deployment_id);
            fs::create_dir_all(&folder).map_err(|error| format!("can't create {}: {error}", folder.display()))?;
            Ok(Box::new(SqliteStore::open(&deployment_database(outside_folder, deployment_id))?))
        }
        StoreAdapter::Postgres(database) => {
            let store_name = format!("{}{deployment_id}", postgres_store_name_prefix(outside_folder)?);
            Ok(Box::new(PostgresStore::open(database.clone(), &store_name)))
        }
    }
}

/// The store holding the action record of what's about no deployment: a
/// file in the data folder, or a store named for this machine, so machines
/// sharing a Postgres database keep theirs apart.
pub fn open_machine_store(adapter: &StoreAdapter, data_folder: &Path, machine: &str) -> Result<DeploymentStore, String> {
    match adapter {
        StoreAdapter::Sqlite => Ok(Box::new(SqliteStore::open(&data_folder.join(MACHINE_DATABASE_FILE_NAME))?)),
        StoreAdapter::Postgres(database) => Ok(Box::new(PostgresStore::open(database.clone(), &format!("{MACHINE_STORE_NAME_PREFIX}{machine}")))),
    }
}

/// Removes what's left of a deployment's store once its data is deleted.
pub fn remove_deployment_store(adapter: &StoreAdapter, outside_folder: &Path, deployment_id: &str) -> Result<(), String> {
    match adapter {
        StoreAdapter::Sqlite => {
            let folder = deployment_folder(outside_folder, deployment_id);
            fs::remove_dir_all(&folder).map_err(|error| format!("can't remove {}: {error}", folder.display()))
        }
        // Its rows went with its data; nothing else is left.
        StoreAdapter::Postgres(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use legion_proto::{Deployment, EntryKind, LogFilter, NewEntry};
    use legion_store_postgres::testing::{test_connection_file, throwaway_database, unique_test_schema_name};

    use super::*;

    fn scratch_outside_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("legiond-store-adapters-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn deployment(id: &str, started_ms: i64) -> Deployment {
        Deployment { id: id.into(), name: id.into(), folder: String::new(), pipeline: "feature".into(), started_ms, closed_ms: None }
    }

    fn note(text: &str) -> NewEntry {
        NewEntry { kind: EntryKind::Note, mission: None, to: None, text: text.into(), answers: None }
    }

    fn texts_of(store: &DeploymentStore, deployment_id: &str) -> Vec<String> {
        store.entries(deployment_id, &LogFilter::default()).unwrap().into_iter().map(|entry| entry.text).collect()
    }

    #[test]
    fn a_shared_store_is_split_into_one_per_deployment_on_opening() {
        let outside_folder = scratch_outside_folder("split");
        let shared = SqliteStore::open(&outside_folder.join(DATABASE_FILE_NAME)).unwrap();
        shared.add_deployment(&deployment("first", 1)).unwrap();
        shared.add_deployment(&deployment("second", 2)).unwrap();
        shared.add_entry("first", "builder", &note("one")).unwrap();
        shared.add_entry("second", "builder", &note("two")).unwrap();
        drop(shared);

        let mut stores = open_deployment_stores(&StoreAdapter::Sqlite, &outside_folder).unwrap();
        stores.sort_by(|first, second| first.0.cmp(&second.0));
        let ids: Vec<&str> = stores.iter().map(|(deployment_id, _)| deployment_id.as_str()).collect();
        assert_eq!(ids, ["first", "second"]);
        assert_eq!(texts_of(&stores[0].1, "first"), ["one"]);
        assert_eq!(texts_of(&stores[1].1, "second"), ["two"]);
        assert_eq!(stores[1].1.deployments().unwrap().len(), 1);
        assert!(!outside_folder.join(DATABASE_FILE_NAME).exists(), "moved aside");
        drop(stores);

        assert_eq!(open_deployment_stores(&StoreAdapter::Sqlite, &outside_folder).unwrap().len(), 2, "opening again finds the same");
        fs::remove_dir_all(&outside_folder).unwrap();
    }

    #[test]
    fn a_new_deployment_gets_a_store_that_goes_with_it() {
        let outside_folder = scratch_outside_folder("new");
        let adapter = StoreAdapter::Sqlite;
        assert!(open_deployment_stores(&adapter, &outside_folder).unwrap().is_empty());
        let store = open_deployment_store(&adapter, &outside_folder, "fresh").unwrap();
        store.add_deployment(&deployment("fresh", 1)).unwrap();
        drop(store);
        assert_eq!(open_deployment_stores(&adapter, &outside_folder).unwrap().len(), 1);
        remove_deployment_store(&adapter, &outside_folder, "fresh").unwrap();
        assert!(open_deployment_stores(&adapter, &outside_folder).unwrap().is_empty());
        fs::remove_dir_all(&outside_folder).unwrap();
    }

    #[test]
    fn a_folder_finds_its_own_deployments_in_postgres() {
        let Some(connection_file) = test_connection_file() else { return };
        let adapter = StoreAdapter::Postgres(throwaway_database(&connection_file, &unique_test_schema_name()));
        let this_folder = Path::new("/data/folders/app-0000000a");
        let other_folder = Path::new("/data/folders/app-0000000ab");
        open_deployment_store(&adapter, this_folder, "fresh").unwrap().add_deployment(&deployment("fresh", 1)).unwrap();
        open_deployment_store(&adapter, other_folder, "other").unwrap().add_deployment(&deployment("other", 2)).unwrap();

        let stores = open_deployment_stores(&adapter, this_folder).unwrap();
        assert_eq!(stores.iter().map(|(deployment_id, _)| deployment_id.as_str()).collect::<Vec<_>>(), ["fresh"]);
        assert_eq!(stores[0].1.deployments().unwrap().len(), 1, "a store holds only its own deployment");
        stores[0].1.close_deployment("fresh", 2).unwrap();
        stores[0].1.delete_deployment("fresh").unwrap();
        remove_deployment_store(&adapter, this_folder, "fresh").unwrap();
        assert!(open_deployment_stores(&adapter, this_folder).unwrap().is_empty());
        assert_eq!(open_deployment_stores(&adapter, other_folder).unwrap().len(), 1);
    }
}
