//! Store adapters: where legiond keeps deployments, missions and logs. Every
//! store legiond opens is opened here, so this is where an adapter is picked.
//! Each deployment has its own store, in its own folder under the folder's
//! `deployments/`; that folder is how the folder knows its deployments.

use std::{
    fs,
    path::{Path, PathBuf},
};

use legion_proto::LEGION;
use legion_store::Store;
use legion_store_sqlite::{split_by_deployment, SqliteStore};

use crate::constants::{DATABASE_FILE_NAME, DEPLOYMENTS_FOLDER_NAME};

pub type DeploymentStore = Box<dyn Store + Send>;

fn deployment_folder(outside_folder: &Path, deployment_id: &str) -> PathBuf {
    outside_folder.join(DEPLOYMENTS_FOLDER_NAME).join(deployment_id)
}

fn deployment_database(outside_folder: &Path, deployment_id: &str) -> PathBuf {
    deployment_folder(outside_folder, deployment_id).join(DATABASE_FILE_NAME)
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

/// Every deployment's store in the folder, by deployment ID.
pub fn open_deployment_stores(outside_folder: &Path) -> Result<Vec<(String, DeploymentStore)>, String> {
    split_shared_store(outside_folder)?;
    let deployments_folder = outside_folder.join(DEPLOYMENTS_FOLDER_NAME);
    let Ok(listing) = fs::read_dir(&deployments_folder) else { return Ok(Vec::new()) };
    listing
        .map(|item| item.map_err(|error| format!("can't read {}: {error}", deployments_folder.display())))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .filter(|deployment_id| deployment_database(outside_folder, deployment_id).is_file())
        .map(|deployment_id| open_deployment_store(outside_folder, &deployment_id).map(|store| (deployment_id, store)))
        .collect()
}

/// Makes the store when the deployment has none yet.
pub fn open_deployment_store(outside_folder: &Path, deployment_id: &str) -> Result<DeploymentStore, String> {
    let folder = deployment_folder(outside_folder, deployment_id);
    fs::create_dir_all(&folder).map_err(|error| format!("can't create {}: {error}", folder.display()))?;
    Ok(Box::new(SqliteStore::open(&deployment_database(outside_folder, deployment_id))?))
}

/// Removes what's left of a deployment's store once its data is deleted.
pub fn remove_deployment_store(outside_folder: &Path, deployment_id: &str) -> Result<(), String> {
    let folder = deployment_folder(outside_folder, deployment_id);
    fs::remove_dir_all(&folder).map_err(|error| format!("can't remove {}: {error}", folder.display()))
}

#[cfg(test)]
mod tests {
    use legion_proto::{Deployment, EntryKind, LogFilter, NewEntry};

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

        let mut stores = open_deployment_stores(&outside_folder).unwrap();
        stores.sort_by(|first, second| first.0.cmp(&second.0));
        let ids: Vec<&str> = stores.iter().map(|(deployment_id, _)| deployment_id.as_str()).collect();
        assert_eq!(ids, ["first", "second"]);
        assert_eq!(texts_of(&stores[0].1, "first"), ["one"]);
        assert_eq!(texts_of(&stores[1].1, "second"), ["two"]);
        assert_eq!(stores[1].1.deployments().unwrap().len(), 1);
        assert!(!outside_folder.join(DATABASE_FILE_NAME).exists(), "moved aside");
        drop(stores);

        assert_eq!(open_deployment_stores(&outside_folder).unwrap().len(), 2, "opening again finds the same");
        fs::remove_dir_all(&outside_folder).unwrap();
    }

    #[test]
    fn a_new_deployment_gets_a_store_that_goes_with_it() {
        let outside_folder = scratch_outside_folder("new");
        assert!(open_deployment_stores(&outside_folder).unwrap().is_empty());
        let store = open_deployment_store(&outside_folder, "fresh").unwrap();
        store.add_deployment(&deployment("fresh", 1)).unwrap();
        drop(store);
        assert_eq!(open_deployment_stores(&outside_folder).unwrap().len(), 1);
        remove_deployment_store(&outside_folder, "fresh").unwrap();
        assert!(open_deployment_stores(&outside_folder).unwrap().is_empty());
        fs::remove_dir_all(&outside_folder).unwrap();
    }
}
