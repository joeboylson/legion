//! Control adapters: other ways to give a deployment work besides the app
//! and the `legion` command. Each is turned on per deployment in the folder's
//! legion.json `controls`, read fresh on every look, so adding or removing
//! one needs no restart. What an adapter does goes through the door as the
//! admin's action, `via: "control:<adapter>"`, like any other.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use legion_control_folder::{dropped_mission_files, file_away, read_dropped_mission, DroppedMission, Filing};
use legion_proto::{Action, ActionResult, Actor, ActorKind, Body, Envelope, Outcome, Subject, Via, NAME};
use serde::{Deserialize, Serialize};

use crate::{daemon::Daemon, setup::read_settings};

/// The folder adapter's name, as legion.json's `adapter` says it.
const FOLDER_ADAPTER_NAME: &str = "folder";

/// `{ "adapter": "folder", "deployment": "main", "path": "/Users/me/inbox" }`
/// in legion.json's `controls`. A relative path is inside the folder.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "adapter", rename_all = "camelCase", deny_unknown_fields)]
pub enum ControlAdapter {
    Folder { deployment: String, path: PathBuf },
}

impl Daemon {
    /// Gives every folder's control adapters one look.
    pub fn run_control_adapters(self: &Arc<Self>) {
        let folders: Vec<PathBuf> = self.state.lock().unwrap().folders.iter().map(|folder| folder.path.clone()).collect();
        folders.iter().for_each(|folder| {
            // A broken legion.json is reported where the setup is read; here it just means no controls.
            let controls = read_settings(folder).map(|settings| settings.controls).unwrap_or_default();
            controls.into_iter().for_each(|control| match control {
                ControlAdapter::Folder { deployment, path } => self.take_dropped_missions(&deployment, &folder.join(path)),
            });
        });
    }

    fn take_dropped_missions(self: &Arc<Self>, deployment_key: &str, inbox: &Path) {
        dropped_mission_files(inbox).into_iter().for_each(|file| {
            let added = read_dropped_mission(&file).and_then(|mission| self.add_dropped_mission(deployment_key, mission));
            let filing = match &added {
                Ok(_) => Filing::Taken,
                Err(error) => {
                    eprintln!("{NAME}d: refused the dropped mission {}: {error}", file.display());
                    Filing::Refused
                }
            };
            if let Err(error) = file_away(inbox, &file, filing) {
                eprintln!("{NAME}d: {error}");
            }
        });
    }

    fn add_dropped_mission(self: &Arc<Self>, deployment_key: &str, mission: DroppedMission) -> Result<(), String> {
        let via = Via::Control(FOLDER_ADAPTER_NAME.into());
        let actor = Actor { kind: ActorKind::Admin, machine: Some(self.events.machine().into()), deployment: None, position: None, via: Some(via) };
        let subject = Subject { deployment: Some(deployment_key.into()), ..Subject::default() };
        let action = Action::MissionAdd { title: mission.title, body: mission.body };
        match self.act(Envelope::new(actor, subject, Body::Action(action))).body {
            Body::Result(ActionResult { outcome: Outcome::Ok(_), .. }) => Ok(()),
            Body::Result(ActionResult { outcome: Outcome::Error(error), .. }) => Err(error),
            other => Err(format!("the door answered with a {}", other.type_name())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_control_names_its_deployment_and_path() {
        let control: ControlAdapter = serde_json::from_str(r#"{ "adapter": "folder", "deployment": "main", "path": "inbox" }"#).unwrap();
        assert_eq!(control, ControlAdapter::Folder { deployment: "main".into(), path: "inbox".into() });
    }

    #[test]
    fn the_folder_adapters_via_names_it_as_legion_json_does() {
        let control = ControlAdapter::Folder { deployment: "main".into(), path: "inbox".into() };
        assert_eq!(serde_json::to_value(control).unwrap()["adapter"], FOLDER_ADAPTER_NAME);
    }

    #[test]
    fn an_unknown_adapter_or_field_is_refused() {
        assert!(serde_json::from_str::<ControlAdapter>(r#"{ "adapter": "carrier-pigeon", "deployment": "main" }"#).is_err());
        assert!(serde_json::from_str::<ControlAdapter>(r#"{ "adapter": "folder", "deployment": "main", "path": "x", "extra": 1 }"#).is_err());
    }
}
