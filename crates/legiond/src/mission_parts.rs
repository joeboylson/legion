//! Splitting a mission's step into parts. The commander splits it; copies of
//! one operator work the parts at the same time, each in its own checkout
//! branched from the mission's; Legion merges each part back as it's done and
//! tells the commander once every part is in. Parts aren't missions: the
//! mission still moves through the pipeline as one.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use legion_proto::{EntryKind, MissionId, NewEntry, Part, Reply, COMMANDER};
use legion_store::PartCheckout;

use crate::{
    constants::{PART_REMOVED_REASON, WORKTREES_FOLDER_NAME},
    daemon::Daemon,
    door::Cause,
    git::{create_part_worktree, is_git_repo, merge_branch, remove_worktree, MergeOutcome},
};

/// A part's branch. Not `<mission branch>/part-1`: git can't keep a branch
/// inside another branch's name.
pub fn part_branch(mission_branch: &str, number: u32) -> String {
    format!("{mission_branch}--part-{number}")
}

pub fn part_checkout_path(worktrees_folder: &Path, mission_folder_name: &str, number: u32) -> PathBuf {
    worktrees_folder.join(format!("{mission_folder_name}--part-{number}"))
}

/// What an operator on a part is told, on top of its mission briefing.
pub fn part_instructions(part: &Part) -> String {
    format!(
        "You're on part {number} of mission {mission}: {brief}\n\nDo only this part; other operators are doing the other parts at the same time, in their own folders. When it's built and committed, report it with the part_done tool (mission {mission}, part {number}), not handoff. Legion merges it into the mission.",
        mission = part.mission.tail(),
        number = part.number,
        brief = part.brief,
    )
}

pub fn part_first_prompt(mission: &MissionId, part: u32) -> String {
    format!("Start on part {part} of mission {}.", mission.tail())
}

pub fn split_note(mission: &MissionId, parts: &[Part]) -> String {
    let listed: Vec<String> = parts.iter().map(|part| format!("{}) {}", part.number, part.brief)).collect();
    format!("mission {} is split into {} parts: {}", mission.tail(), parts.len(), listed.join("; "))
}

pub fn all_merged_message(mission: &MissionId) -> String {
    format!("Every part of mission {} is merged into its branch. Pass it to the next step in the pipeline, as one mission.", mission.tail())
}

pub fn part_clash_message(mission: &MissionId, part: u32, mission_branch: &str, files: &[String]) -> String {
    format!(
        "Part {part} of mission {} clashes with the mission in {}. In your folder, run `git merge {mission_branch}`, fix only the clash (keeping both sides where both belong), commit, then use part_done again.",
        mission.tail(),
        files.join(", ")
    )
}

impl Daemon {
    pub fn split_mission(&self, deployment_key: &str, mission: &MissionId, briefs: &[String], cause: Cause) -> Result<Reply, String> {
        let (deployment_id, parts) = {
            let state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_open_deployment(deployment_key)?;
            let folder = &state.folders[folder_index];
            if !is_git_repo(&folder.path) {
                return Err(format!("{} isn't in git, so its missions can't be split into separate checkouts", folder.path.display()));
            }
            let store = folder.store(&deployment.id)?;
            let worktree = store
                .worktree(mission)?
                .filter(|worktree| !worktree.is_removed)
                .ok_or_else(|| format!("mission {} has no checkout yet; start someone on it before splitting it", mission.tail()))?;
            let mission_folder_name = Path::new(&worktree.path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let first_number = store.parts(mission)?.len() as u32 + 1;
            let worktrees_folder = folder.outside_folder.join(WORKTREES_FOLDER_NAME);
            let parts = briefs
                .iter()
                .zip(first_number..)
                .map(|(brief, number)| {
                    let checkout = PartCheckout {
                        part: Part { mission: mission.clone(), number, brief: brief.clone(), is_merged: false },
                        path: part_checkout_path(&worktrees_folder, &mission_folder_name, number).to_string_lossy().into_owned(),
                        branch: part_branch(&worktree.branch, number),
                    };
                    create_part_worktree(&folder.path, Path::new(&checkout.path), &checkout.branch, &worktree.branch)?;
                    store.add_part(&checkout)?;
                    Ok(checkout.part)
                })
                .collect::<Result<Vec<Part>, String>>()?;
            (deployment.id, parts)
        };
        let note = NewEntry { kind: EntryKind::Note, mission: Some(mission.clone().into()), to: None, text: split_note(mission, &parts), answers: None };
        self.write_entry(Some(cause), &deployment_id, COMMANDER, note)?;
        Ok(Reply::Parts { parts })
    }

    /// Merges a done part into its mission. A clash goes back to whoever
    /// did the part; once every part is in, the commander hears.
    pub fn finish_part(self: &Arc<Self>, deployment_key: &str, reporter: &str, mission: &MissionId, number: u32, note: &str, cause: Cause) -> Result<Reply, String> {
        let (deployment_id, outcome, is_last, mission_branch) = {
            let mut guard = self.state.lock().unwrap();
            let state = &mut *guard;
            let (folder_index, deployment) = state.find_open_deployment(deployment_key)?;
            let folder = &state.folders[folder_index];
            let mission_tail = mission.tail();
            let store = folder.store(&deployment.id)?;
            let worktree = store.worktree(mission)?.ok_or_else(|| format!("mission {mission_tail} has no checkout"))?;
            let parts = store.parts(mission)?;
            let checkout = parts.iter().find(|checkout| checkout.part.number == number).ok_or_else(|| format!("mission {mission_tail} has no part {number}"))?;
            if checkout.part.is_merged {
                return Err(format!("part {number} of mission {mission_tail} is already merged"));
            }
            let outcome = merge_branch(Path::new(&worktree.path), &checkout.branch)?;
            if outcome == MergeOutcome::Merged {
                store.mark_part_merged(mission, number)?;
                remove_worktree(&folder.path, Path::new(&checkout.path), &checkout.branch)?;
                // Its checkout is gone, so its session has nothing left to work in.
                state
                    .sessions
                    .values_mut()
                    .filter(|session| session.deployment == deployment.id && session.mission.as_ref() == Some(mission) && session.part == Some(number))
                    .try_for_each(|session| session.stop(PART_REMOVED_REASON))?;
            }
            let is_last = parts.iter().all(|other| other.part.is_merged || other.part.number == number);
            (deployment.id, outcome, is_last, worktree.branch)
        };
        match outcome {
            MergeOutcome::Merged => {
                let text = format!("part {number} merged into mission {}: {note}", mission.tail());
                let merged = NewEntry { kind: EntryKind::Note, mission: Some(mission.clone().into()), to: None, text, answers: None };
                let entry = self.write_entry(Some(cause), &deployment_id, reporter, merged)?;
                if is_last {
                    let all_in = NewEntry { kind: EntryKind::Message, mission: Some(mission.clone().into()), to: Some(COMMANDER.into()), text: all_merged_message(mission), answers: None };
                    self.post_as_legion(&deployment_id, all_in, Some(cause))?;
                }
                Ok(Reply::Entry { entry })
            }
            MergeOutcome::Clash { files } => {
                let text = part_clash_message(mission, number, &mission_branch, &files);
                let back = NewEntry { kind: EntryKind::Message, mission: Some(mission.clone().into()), to: Some(reporter.into()), text, answers: None };
                Ok(Reply::Entry { entry: self.post_as_legion(&deployment_id, back, Some(cause))? })
            }
        }
    }

    /// A mission's parts, for reading it.
    pub fn mission_parts(&self, deployment_key: &str, mission: &MissionId) -> Result<Vec<Part>, String> {
        let state = self.state.lock().unwrap();
        Ok(state.deployment_store(deployment_key)?.parts(mission)?.into_iter().map(|checkout| checkout.part).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::test_mission_id;

    #[test]
    fn a_part_branches_beside_its_mission() {
        assert_eq!(part_branch("mission/000012-print-page", 2), "mission/000012-print-page--part-2");
        assert_eq!(part_checkout_path(Path::new("/wt"), "000012-print-page", 2), PathBuf::from("/wt/000012-print-page--part-2"));
    }

    #[test]
    fn an_operator_on_a_part_does_only_that_and_reports_with_part_done() {
        let text = part_instructions(&Part { mission: test_mission_id(12), number: 2, brief: "the tag counts".into(), is_merged: false });
        assert!(text.starts_with("You're on part 2 of mission 000012: the tag counts"));
        assert!(text.contains("part_done tool (mission 000012, part 2)"));
    }

    #[test]
    fn the_split_and_a_clash_say_what_happened() {
        let part = |number: u32, brief: &str| Part { mission: test_mission_id(9), number, brief: brief.into(), is_merged: false };
        let parts = [part(1, "table"), part(2, "styles")];
        assert_eq!(split_note(&test_mission_id(9), &parts), "mission 000009 is split into 2 parts: 1) table; 2) styles");
        assert!(part_clash_message(&test_mission_id(9), 2, "mission/000009-x", &["style.css".into()]).contains("of mission 000009 clashes with the mission in style.css. In your folder, run `git merge mission/000009-x`"));
    }
}
