//! What a session says about itself, through its add-on or read from its
//! OpenCode server, and what it was handed: reports go through the door as
//! `session.report` actions from that session, and each entry handed over is
//! an `entry.delivered` event.

use std::sync::Arc;

use legion_proto::{Action, Actor, ActorKind, Body, Caller, Entry, Envelope, EventBody, NewEntry, Subject, Via};

use crate::{
    constants::KNOWN_ADDON_VERSIONS,
    daemon::{ActivityReport, Daemon},
    door::Cause,
    sessions::Session,
};

/// Keeps what a report says beside the session's state (its add-on, model
/// and how full it is). True when it changes what the session is doing, which
/// is what makes it an action; a report Legion can't read the state of, or one
/// that repeats the last, changes nothing.
pub fn take_report_details(session: &mut Session, report: &ActivityReport) -> bool {
    if let Some(version) = &report.addon_version {
        session.can_see_state = KNOWN_ADDON_VERSIONS.contains(&version.as_str());
    }
    if report.model.is_some() {
        session.model = report.model.clone();
    }
    if report.context_percent.is_some() {
        session.context_percent = report.context_percent;
    }
    let is_unchanged = session.activity == report.activity && session.detail == report.detail;
    session.can_see_state && !is_unchanged
}

impl Daemon {
    /// The session at `position`, as Legion relays what its harness says.
    fn session_actor(&self, deployment: &str, position: &str, via: Via) -> Actor {
        Actor { kind: ActorKind::Session, machine: Some(self.events.machine().into()), deployment: Some(deployment.into()), position: Some(position.into()), via: Some(via) }
    }

    /// A report from the session `session_id`, reaching Legion `via` its
    /// add-on or its server. False when legiond doesn't know the session.
    pub fn report_session(self: &Arc<Self>, session_id: &str, report: ActivityReport, via: Via) -> Result<bool, String> {
        let reporter = {
            let mut state = self.state.lock().unwrap();
            let Some(session) = state.sessions.get_mut(session_id) else { return Ok(false) };
            take_report_details(session, &report).then(|| (session.deployment.clone(), session.position.clone(), session.mission.clone()))
        };
        let Some((deployment, position, mission)) = reporter else { return Ok(true) };
        let actor = self.session_actor(&deployment, &position, via);
        let subject = Subject { deployment: Some(deployment), mission: mission.map(String::from), position: Some(position), ..Subject::default() };
        let ActivityReport { activity, detail, addon_version, model, context_percent, final_answer } = report;
        let action = Action::SessionReport { activity, detail, addon_version, model, context_percent, final_answer };
        let taken = self.act_unwaited(Envelope::new(actor, subject, Body::Action(action)));
        // The session can end, or its deployment go, between the check above and the door.
        let is_session_gone = || !self.state.lock().unwrap().sessions.contains_key(session_id);
        match taken {
            Ok(_) => Ok(true),
            Err(_) if is_session_gone() => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The door's side of a report: the session it's from takes it.
    pub fn apply_session_report(self: &Arc<Self>, caller: &Caller, report: ActivityReport, cause: Cause) -> Result<(), String> {
        let session_id = {
            let state = self.state.lock().unwrap();
            let found = state.sessions.iter().find(|(_, session)| session.deployment == caller.deployment && session.position == caller.position);
            found.map(|(session_id, _)| session_id.clone()).ok_or_else(|| format!("{} isn't running in this deployment", caller.position))?
        };
        self.apply_activity_report(&session_id, report, cause);
        Ok(())
    }

    /// A line an OpenCode session's server wrote as a step ended, from that
    /// session through the door.
    pub fn post_step_line(self: &Arc<Self>, deployment: &str, position: &str, entry: NewEntry) -> Result<(), String> {
        let actor = self.session_actor(deployment, position, Via::Opencode);
        let subject = Subject { deployment: Some(deployment.into()), mission: entry.mission.clone(), position: Some(position.into()), ..Subject::default() };
        let NewEntry { kind, to, text, answers, .. } = entry;
        self.act_unwaited(Envelope::new(actor, subject, Body::Action(Action::EntryPost { kind, to, text, answers }))).map(|_| ())
    }

    /// Tells watchers each entry was handed to `position`, naming the
    /// `entry.added` event it came out as when that's still remembered.
    pub fn announce_delivered(&self, position: &str, entries: &[Entry]) {
        entries.iter().for_each(|entry| {
            let subject = Subject { deployment: Some(entry.deployment.clone()), mission: entry.mission.clone().map(String::from), position: Some(position.into()), ..Subject::default() };
            let added = self.added_events.event_of(&entry.deployment, entry.id);
            self.events.send(EventBody::EntryDelivered { entry: entry.clone() }, subject, added);
        });
    }
}
