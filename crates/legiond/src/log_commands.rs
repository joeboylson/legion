//! Adding to and reading the deployment log.

use std::sync::Arc;

use legion_proto::{EntryKind, LogFilter, MissionId, MissionStatus, NewEntry, Reply};

use crate::{
    daemon::Daemon,
    door::Cause,
    entry_routing::{copy_on_mission, route_entry, RoutingFacts},
    opencode_turn_end::ends_the_turn,
};

impl Daemon {
    pub fn post_from_caller(self: &Arc<Self>, deployment_key: &str, author: &str, entry: NewEntry, cause: Cause) -> Result<Reply, String> {
        let mut unreachable = None;
        let (deployment_id, routed) = {
            let state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_deployment(deployment_key)?;
            let store = state.folders[folder_index].store(&deployment.id)?;
            let mission_id = entry.mission.as_deref().map(|key| state.resolve_mission(&deployment.id, key)).transpose()?;
            let entry = NewEntry { mission: mission_id.clone().map(String::from), ..entry };
            let mission = mission_id.as_ref().map(|known| store.mission(&deployment.id, known)).transpose()?;
            let question = match entry.answers {
                Some(question_id) => store
                    .entry(&deployment.id, question_id)?
                    .filter(|asked| matches!(asked.kind, EntryKind::Question | EntryKind::Decision))
                    .map(|asked| (asked.from, asked.mission)),
                None => None,
            };
            let deployment_sessions: Vec<(String, Option<MissionId>)> = state
                .sessions
                .values()
                .filter(|session| session.deployment == deployment.id)
                .map(|session| (session.position.clone(), session.mission.clone()))
                .collect();
            let author_mission = deployment_sessions.iter().find(|(position, _)| position == author).and_then(|(_, on)| on.clone());
            let about_mission = mission_id.or(author_mission);
            let mission_copy = match (&entry.kind, &entry.to) {
                (EntryKind::Message, Some(to)) => copy_on_mission(to, about_mission.as_ref(), &deployment_sessions),
                _ => None,
            };
            let target = mission_copy.as_ref().or(entry.to.as_ref());
            if let (EntryKind::Message, Some(to)) = (&entry.kind, target) {
                if !state.is_position_reachable(&deployment.id, to) {
                    unreachable = Some((to.clone(), about_mission.clone()));
                }
            }
            let recipient_mission = match (&entry.kind, mission_copy.as_ref().or(entry.to.as_ref())) {
                (EntryKind::Message, Some(to)) => deployment_sessions.iter().find(|(position, _)| position == to).and_then(|(_, on)| on.clone()),
                _ => None,
            };
            let question_mission_is_done = question
                .as_ref()
                .and_then(|(_, asked_on)| asked_on.as_ref())
                .and_then(|asked_on| store.mission(&deployment.id, asked_on).ok())
                .is_some_and(|asked_on| asked_on.status == MissionStatus::Done);
            let facts = RoutingFacts { question, question_mission_is_done, mission_holder: mission.and_then(|known| known.holder), mission_copy, recipient_mission };
            (deployment.id, route_entry(entry, facts)?)
        };
        if let Some((to, mission)) = unreachable {
            let note = format!("{author}'s message to {to} wasn't sent: {to} isn't running");
            self.post_as_legion(&deployment_id, NewEntry { kind: EntryKind::Note, mission: mission.map(String::from), to: None, text: note, answers: None }, Some(cause)).ok();
            return Err(format!("{to} isn't running: hand off to it instead, or ask the commander to start it"));
        }
        let posted = self.write_entry(Some(cause), &deployment_id, author, routed)?;
        if let (EntryKind::Answer, Some(question)) = (posted.kind, posted.answers) {
            self.settle_channel_hold(&deployment_id, question, &posted.text, cause);
        }
        if ends_the_turn(posted.kind) {
            self.end_opencode_turn(&deployment_id, author);
        }
        Ok(Reply::Entry { entry: posted })
    }

    pub fn read_log(&self, deployment_key: &str, filter: &LogFilter) -> Result<Reply, String> {
        let state = self.state.lock().unwrap();
        let (_, deployment) = state.find_deployment(deployment_key)?;
        Ok(Reply::Entries { entries: state.deployment_store(&deployment.id)?.entries(&deployment.id, filter)? })
    }
}
