//! A folder legiond runs, its outside folder, and the list of folders.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use legion_proto::{Deployment, Entry, EntryKind, Folder};
use legion_store::Store;

use crate::{
    constants::{FOLDERS_FOLDER_NAME, FOLDER_REGISTRY_FILE_NAME, MISSIONS_FOLDER_NAME},
    ids::short_hash,
    setup::{operator_names, pipeline_names, read_settings},
    store_adapters::{open_deployment_store, open_deployment_stores, remove_deployment_store, DeploymentStore, StoreAdapter},
};

pub struct FolderState {
    pub path: PathBuf,
    pub name: String,
    /// Where its missions, worktrees and deployments' stores live, outside the repo.
    pub outside_folder: PathBuf,
    /// By deployment ID.
    stores: HashMap<String, DeploymentStore>,
    store_adapter: StoreAdapter,
    pub deployments: Vec<Deployment>,
}

/// One per folder: its name, plus a hash of its path so two repos with the
/// same name don't share one.
pub fn outside_folder_for(data_folder: &Path, folder: &Path, folder_name: &str) -> PathBuf {
    let path_hash = short_hash(folder.to_string_lossy().as_bytes());
    data_folder.join(FOLDERS_FOLDER_NAME).join(format!("{folder_name}-{path_hash}"))
}

impl FolderState {
    pub fn open(data_folder: &Path, path: &Path, store_adapter: &StoreAdapter) -> Result<FolderState, String> {
        let settings = read_settings(path)?;
        let outside_folder = outside_folder_for(data_folder, path, &settings.name);
        let missions_folder = outside_folder.join(MISSIONS_FOLDER_NAME);
        fs::create_dir_all(&missions_folder).map_err(|error| format!("can't create {}: {error}", missions_folder.display()))?;
        let stores: HashMap<String, DeploymentStore> = open_deployment_stores(store_adapter, &outside_folder)?.into_iter().collect();
        let folder_path = path.to_string_lossy().into_owned();
        let mut deployments: Vec<Deployment> = stores
            .values()
            .map(|store| store.deployments())
            .collect::<Result<Vec<_>, String>>()?
            .concat()
            .into_iter()
            .map(|deployment| Deployment { folder: folder_path.clone(), ..deployment })
            .collect();
        deployments.sort_by_key(|deployment| deployment.started_ms);
        Ok(FolderState { path: path.to_path_buf(), name: settings.name, outside_folder, stores, store_adapter: store_adapter.clone(), deployments })
    }

    /// Where a deployment's missions and log are kept.
    pub fn store(&self, deployment_id: &str) -> Result<&dyn Store, String> {
        self.stores
            .get(deployment_id)
            .map(|store| store.as_ref() as &dyn Store)
            .ok_or_else(|| format!("deployment {deployment_id} has no store in {}", self.name))
    }

    /// Every deployment's store.
    pub fn stores(&self) -> impl Iterator<Item = &dyn Store> {
        self.stores.values().map(|store| store.as_ref() as &dyn Store)
    }

    /// Gives a new deployment its own store.
    pub fn add_deployment(&mut self, deployment: Deployment) -> Result<(), String> {
        let store = open_deployment_store(&self.store_adapter, &self.outside_folder, &deployment.id)?;
        store.add_deployment(&deployment)?;
        self.stores.insert(deployment.id.clone(), store);
        self.deployments.push(deployment);
        Ok(())
    }

    /// Deletes a closed deployment and its store with everything in it.
    pub fn delete_deployment(&mut self, deployment_id: &str) -> Result<(), String> {
        self.store(deployment_id)?.delete_deployment(deployment_id)?;
        self.stores.remove(deployment_id);
        self.deployments.retain(|known| known.id != deployment_id);
        remove_deployment_store(&self.store_adapter, &self.outside_folder, deployment_id)
    }

    /// The newest entries of a kind across every deployment in the folder,
    /// oldest first: what earlier runs left for later ones.
    pub fn recent_entries_of_kind(&self, kind: EntryKind, count: usize) -> Result<Vec<Entry>, String> {
        let each_deployments_newest = self.stores.values().map(|store| store.recent_entries_of_kind(kind, count)).collect::<Result<Vec<_>, String>>()?;
        Ok(newest_entries(each_deployments_newest.concat(), count))
    }

    pub fn info(&self) -> Folder {
        Folder {
            path: self.path.to_string_lossy().into_owned(),
            name: self.name.clone(),
            pipelines: pipeline_names(&self.path),
            operators: operator_names(&self.path),
        }
    }

    /// A folder is named by its name or its path.
    pub fn is_named(&self, key: &str) -> bool {
        let is_same_path = PathBuf::from(key).canonicalize().is_ok_and(|path| path == self.path);
        self.name == key || is_same_path
    }
}

/// Oldest first. An entry's ID only counts within its deployment, so across
/// deployments the time orders them.
fn newest_entries(entries: Vec<Entry>, count: usize) -> Vec<Entry> {
    let mut by_time = entries;
    by_time.sort_by(|first, second| (first.at_ms, &first.deployment, first.id).cmp(&(second.at_ms, &second.deployment, second.id)));
    let older_count = by_time.len().saturating_sub(count);
    by_time.into_iter().skip(older_count).collect()
}

pub fn read_folder_registry(data_folder: &Path) -> Vec<PathBuf> {
    fs::read_to_string(data_folder.join(FOLDER_REGISTRY_FILE_NAME))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<PathBuf>>(&text).ok())
        .unwrap_or_default()
}

pub fn write_folder_registry(data_folder: &Path, folders: &[FolderState]) -> Result<(), String> {
    let paths: Vec<&PathBuf> = folders.iter().map(|folder| &folder.path).collect();
    let text = serde_json::to_string_pretty(&paths).map_err(|error| error.to_string())?;
    let registry_path = data_folder.join(FOLDER_REGISTRY_FILE_NAME);
    fs::write(&registry_path, text).map_err(|error| format!("can't write {}: {error}", registry_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_different_paths_get_different_outside_folders() {
        let data = Path::new("/data");
        let first = outside_folder_for(data, Path::new("/a/app"), "app");
        let second = outside_folder_for(data, Path::new("/b/app"), "app");
        assert_ne!(first, second);
        assert!(first.starts_with("/data/folders"));
        assert!(first.file_name().unwrap().to_string_lossy().starts_with("app-"));
    }

    #[test]
    fn the_newest_entries_across_deployments_go_by_time() {
        let entry = |deployment: &str, id: i64, at_ms: i64| Entry {
            id,
            deployment: deployment.into(),
            at_ms,
            mission: None,
            from: "commander".into(),
            to: None,
            kind: EntryKind::Postmortem,
            text: format!("{deployment}{id}"),
            answers: None,
        };
        let entries = vec![entry("a", 1, 100), entry("a", 7, 400), entry("b", 2, 300), entry("b", 3, 500)];
        let texts: Vec<String> = newest_entries(entries.clone(), 3).into_iter().map(|entry| entry.text).collect();
        assert_eq!(texts, ["b2", "a7", "b3"]);
        assert_eq!(newest_entries(entries, 10).len(), 4);
    }

    #[test]
    fn a_missing_registry_means_no_folders() {
        assert!(read_folder_registry(Path::new("/nowhere/at/all")).is_empty());
    }
}
