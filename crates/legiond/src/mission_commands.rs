//! Creating, reading and finishing missions.

use std::{fs, sync::Arc};

use legion_proto::{EntryKind, MissionId, MissionStatus, NewEntry, Reply, COMMANDER, HUMAN, STRATEGIST};

use crate::{
    constants::MISSIONS_FOLDER_NAME,
    daemon::Daemon,
    door::Cause,
    git::{finish_mission_branch, FinishOutcome},
    ids::new_mission_id,
    naming::mission_slug,
    session_lifecycle::end_mission_sessions,
    setup::read_settings,
};

/// The file a mission is written to: its ID, so the files sort by when the
/// missions were made, and its title.
pub fn mission_file_name(mission: &MissionId, title: &str) -> String {
    format!("{}-{}.md", mission.as_str(), mission_slug(title))
}

/// What the strategist is asked once a mission is finished.
pub fn postmortem_request(mission: &MissionId) -> String {
    let mission = mission.tail();
    format!("Mission {mission} is finished. Write its postmortem with the postmortem tool (mission {mission}): what slowed it down, what sped it up, and what to do differently next run, in a few short lines. Read its log first (the log tool, mission {mission}).")
}

/// The deployment log entry for how a finish went.
/// A mission with no branch here closes with nothing to move.
pub fn no_branch_finish_entry(mission: &MissionId) -> NewEntry {
    NewEntry {
        kind: EntryKind::Finished,
        mission: Some(mission.clone().into()),
        to: None,
        text: format!("mission {} closed; it has no branch in this folder, so there's nothing to move", mission.tail()),
        answers: None,
    }
}

pub fn finish_entry(outcome: FinishOutcome, mission: &MissionId, branch: &str, base: &str) -> NewEntry {
    let (kind, to, text) = match outcome {
        FinishOutcome::Moved => (EntryKind::Finished, None, format!("{base} moved up to {branch}")),
        FinishOutcome::Replayed { was_checked } => {
            let check_note = if was_checked { ", the check passed" } else { "" };
            (EntryKind::Finished, None, format!("{base} had moved on: replayed {branch} onto it{check_note}, and moved {base} up"))
        }
        FinishOutcome::NoChanges => (EntryKind::Finished, None, format!("{branch} had no commits; nothing to move")),
        // Left done: the builder fixes only the clash and reports done again,
        // then the finish runs again with no new round of checks.
        FinishOutcome::Clash { files } => (
            EntryKind::Message,
            Some(COMMANDER.to_string()),
            format!(
                "{branch} clashes with {base} in {}. Send it to the operator that built mission {}: it runs `git rebase {base}` in the mission's folder, fixes only the clash (keeping both sides where both belong), checks the change still works, commits, and reports the mission done again. Then use the finish tool again; it doesn't need to go through the checks again.",
                files.join(", "),
                mission.tail()
            ),
        ),
        FinishOutcome::NeedsHuman(reason) => {
            (EntryKind::Blocked, Some(HUMAN.to_string()), format!("{branch} can't finish on its own: {reason}. It's left as it is for you."))
        }
    };
    NewEntry { kind, mission: Some(mission.clone().into()), to, text, answers: None }
}

/// The log entry for a mission marked done by someone other than its operator.
pub fn marked_done_entry(mission: &MissionId, by: &str, why: &str) -> NewEntry {
    NewEntry { kind: EntryKind::Done, mission: Some(mission.clone().into()), to: None, text: format!("marked done by {by}: {why}"), answers: None }
}

impl Daemon {
    pub fn add_mission(&self, deployment_key: &str, title: &str, body: &str, cause: Cause) -> Result<Reply, String> {
        let (deployment_id, mission_id) = {
            let state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_open_deployment(deployment_key)?;
            let folder = &state.folders[folder_index];
            let mission_id = new_mission_id()?;
            let mission_path = folder.outside_folder.join(MISSIONS_FOLDER_NAME).join(mission_file_name(&mission_id, title));
            fs::write(&mission_path, format!("# {title}\n\n{}\n", body.trim()))
                .map_err(|error| format!("can't write {}: {error}", mission_path.display()))?;
            folder.store(&deployment.id)?.add_mission(&mission_id, &deployment.id, title, &mission_path.to_string_lossy())?;
            (deployment.id, mission_id)
        };
        let added = NewEntry { kind: EntryKind::MissionAdded, mission: Some(mission_id.clone().into()), to: Some(COMMANDER.into()), text: title.to_string(), answers: None };
        self.write_entry(Some(cause), &deployment_id, HUMAN, added)?;
        let state = self.state.lock().unwrap();
        Ok(Reply::Missions { missions: vec![state.deployment_store(&deployment_id)?.mission(&deployment_id, &mission_id)?] })
    }

    pub fn list_missions(&self, deployment_key: &str) -> Result<Reply, String> {
        let state = self.state.lock().unwrap();
        let (folder_index, deployment) = state.find_deployment(deployment_key)?;
        Ok(Reply::Missions { missions: state.folders[folder_index].store(&deployment.id)?.missions(&deployment.id)? })
    }

    pub fn read_mission(&self, deployment_key: &str, mission_id: &MissionId) -> Result<Reply, String> {
        let (mission, body) = {
            let state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_deployment(deployment_key)?;
            state.mission_with_body(folder_index, &deployment.id, mission_id)?
        };
        let parts = self.mission_parts(deployment_key, mission_id)?;
        Ok(Reply::Mission { mission, body, parts })
    }

    /// For a mission whose operator never reported it done: logs who marked it
    /// and why, then finishes it the same way as the finish command.
    pub fn mark_mission_done(self: &Arc<Self>, deployment_key: &str, by: &str, mission_id: &MissionId, why: &str, cause: Cause) -> Result<Reply, String> {
        let deployment_id = {
            let state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_open_deployment(deployment_key)?;
            let mission = state.folders[folder_index].store(&deployment.id)?.mission(&deployment.id, mission_id)?;
            if mission.status == MissionStatus::Done {
                return Err(format!("mission {} is already done; finish it instead", mission_id.tail()));
            }
            deployment.id.clone()
        };
        self.write_entry(Some(cause), &deployment_id, by, marked_done_entry(mission_id, by, why))?;
        self.finish_mission(&deployment_id, mission_id, cause)
    }

    pub fn finish_mission(self: &Arc<Self>, deployment_key: &str, mission_id: &MissionId, cause: Cause) -> Result<Reply, String> {
        let (deployment_id, entry, has_strategist) = {
            let mut guard = self.state.lock().unwrap();
            // Through one borrow, so its folders and sessions can be used apart.
            let state = &mut *guard;
            let (folder_index, deployment) = state.find_deployment(deployment_key)?;
            let folder = &state.folders[folder_index];
            let store = folder.store(&deployment.id)?;
            let mission = store.mission(&deployment.id, mission_id)?;
            if mission.status != MissionStatus::Done {
                return Err(format!("mission {} isn't done yet", mission_id.tail()));
            }
            let worktree = store.worktree(mission_id)?.filter(|worktree| !worktree.is_removed);
            // A folder that isn't a git repo gives a mission no branch of its
            // own: its work lands elsewhere (pull requests in other repos), so
            // finishing only closes the mission.
            let (is_finished, entry) = match worktree {
                None => (true, no_branch_finish_entry(mission_id)),
                Some(worktree) => {
                    let check_command = read_settings(&folder.path)?.check;
                    let outcome = finish_mission_branch(&folder.path, &worktree, check_command.as_deref())?;
                    let is_finished = !matches!(outcome, FinishOutcome::NeedsHuman(_) | FinishOutcome::Clash { .. });
                    if is_finished {
                        store.mark_worktree_removed(mission_id)?;
                    }
                    (is_finished, finish_entry(outcome, mission_id, &worktree.branch, &worktree.base))
                }
            };
            let has_strategist = is_finished && state.running_positions(&deployment.id).iter().any(|position| position == STRATEGIST);
            if is_finished {
                // Operators stay idle between handoffs in case the work comes
                // back; once it's finished, nothing will.
                end_mission_sessions(&mut state.sessions, &deployment.id, mission_id)?;
            }
            (deployment.id, entry, has_strategist)
        };
        let finished = self.post_as_legion(&deployment_id, entry, Some(cause))?;
        if has_strategist {
            let request = NewEntry { kind: EntryKind::Message, mission: Some(mission_id.clone().into()), to: Some(STRATEGIST.into()), text: postmortem_request(mission_id), answers: None };
            self.post_as_legion(&deployment_id, request, Some(cause))?;
        }
        Ok(Reply::Entry { entry: finished })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::test_mission_id;

    #[test]
    fn the_strategist_is_asked_for_a_postmortem_of_the_mission() {
        let text = postmortem_request(&test_mission_id(7));
        assert!(text.starts_with("Mission 000007 is finished."));
        assert!(text.contains("postmortem tool (mission 000007)") && text.contains("log tool, mission 000007"));
    }

    #[test]
    fn a_mark_done_says_who_and_why() {
        let entry = marked_done_entry(&test_mission_id(4), "commander", "the checker handed off to done");
        assert_eq!((entry.kind, entry.mission, entry.to), (EntryKind::Done, Some(test_mission_id(4).into()), None));
        assert_eq!(entry.text, "marked done by commander: the checker handed off to done");
    }

    #[test]
    fn mission_files_are_named_by_id_and_title() {
        assert_eq!(mission_file_name(&test_mission_id(7), "Add a hello file"), "01JA2B3C4D5E6F7G8H9J000007-add-a-hello-file.md");
    }

    #[test]
    fn a_clean_finish_is_logged_as_finished() {
        let entry = finish_entry(FinishOutcome::Moved, &test_mission_id(2), "mission/x", "main");
        assert_eq!((entry.kind, entry.to, entry.mission), (EntryKind::Finished, None, Some(test_mission_id(2).into())));
        assert_eq!(entry.text, "main moved up to mission/x");
    }

    #[test]
    fn a_replay_says_whether_it_was_checked() {
        let checked = finish_entry(FinishOutcome::Replayed { was_checked: true }, &test_mission_id(2), "b", "main");
        let unchecked = finish_entry(FinishOutcome::Replayed { was_checked: false }, &test_mission_id(2), "b", "main");
        assert!(checked.text.contains("the check passed"));
        assert!(!unchecked.text.contains("check"));
    }

    #[test]
    fn a_clash_goes_to_the_commander_and_names_the_files() {
        let entry = finish_entry(FinishOutcome::Clash { files: vec!["style.css".into(), "app.js".into()] }, &test_mission_id(15), "mission/000015-x", "main");
        assert_eq!((entry.kind, entry.to.as_deref()), (EntryKind::Message, Some(COMMANDER)));
        assert!(entry.text.contains("in style.css, app.js"));
        assert!(entry.text.contains("doesn't need to go through the checks again"));
        assert!(entry.text.contains("built mission 000015:"));
    }

    #[test]
    fn a_stuck_finish_goes_to_the_human_as_blocked() {
        let entry = finish_entry(FinishOutcome::NeedsHuman("it clashes".into()), &test_mission_id(2), "b", "main");
        assert_eq!((entry.kind, entry.to.as_deref()), (EntryKind::Blocked, Some(HUMAN)));
        assert!(entry.text.contains("it clashes"));
    }
}
