//! The door: every action legiond takes comes in here as an envelope and
//! leaves a result tied to it by `reply_to`. Hooks and the action record go
//! here, so nothing gets around them. An action that changes something is
//! written to the record once it has run, with its result straight after;
//! a read and its result are left out. Watchers hear of an action that
//! went through, whoever took it, so the events it led to have a cause
//! they can see.

use std::sync::Arc;

use legion_proto::{role_of_position, Action, ActionResult, Actor, ActorKind, Body, Caller, Entry, Envelope, EventBody, LogFilter, MissionId, NewEntry, Outcome, Reply, Subject, ENVELOPE_VERSION, HUMAN, LEGION};
use ulid::Ulid;

use crate::{
    access::{is_harness_via, session_action_targets},
    daemon::{ActivityReport, Daemon},
    session_commands::StartRequest,
};

/// The action an entry is written because of. Only the door makes one, so
/// every entry in a log traces back to an action that came through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cause(Ulid);

impl Cause {
    pub fn id(self) -> Ulid {
        self.0
    }
}

/// What `subject` must name for an action, by the field's name.
fn named<'a>(id: &'a Option<String>, field: &str) -> Result<&'a str, String> {
    id.as_deref().ok_or_else(|| format!("say which {field}: the subject has no {field}"))
}

impl Daemon {
    /// Takes an action whose actor is already settled by where it came in,
    /// and returns its result.
    pub fn act(self: &Arc<Self>, envelope: Envelope) -> Envelope {
        let is_recorded = envelope.v == ENVELOPE_VERSION && matches!(&envelope.body, Body::Action(action) if !action.is_read());
        let recorded_action = is_recorded.then(|| envelope.clone());
        let Envelope { v, id, actor, subject, body, .. } = envelope;
        let name = body.name();
        let outcome = match body {
            _ if v != ENVELOPE_VERSION => Err(format!("this legiond reads envelope version {ENVELOPE_VERSION}, not {v}")),
            Body::Action(action) => self.take_action(&actor, &subject, action, Cause(id)),
            other => Err(format!("legiond takes actions, not {}s", other.type_name())),
        };
        let has_gone_through = outcome.is_ok();
        let result = self.result_of(name, Some(id), subject, outcome);
        if let Some(action) = recorded_action {
            if has_gone_through {
                self.events.send_envelope(action.clone());
            }
            self.events.record(action);
            self.events.record(result.clone());
        }
        result
    }

    /// The result envelope for an action, from Legion on this machine.
    pub fn result_of(&self, name: String, reply_to: Option<Ulid>, subject: Subject, outcome: Result<Reply, String>) -> Envelope {
        let outcome = match outcome {
            Ok(reply) => Outcome::Ok(reply),
            Err(error) => Outcome::Error(error),
        };
        Envelope::new(self.events.legion_actor(), subject, Body::Result(ActionResult { name, reply_to, outcome }))
    }

    /// Adds an entry to a deployment's log and tells everyone watching, with
    /// the action it was written because of.
    pub fn write_entry(&self, cause: Cause, deployment_id: &str, author: &str, entry: NewEntry) -> Result<Entry, String> {
        let added = {
            let state = self.state.lock().unwrap();
            state.deployment_store(deployment_id)?.add_entry(deployment_id, author, &entry)?
        };
        let subject = Subject { deployment: Some(added.deployment.clone()), mission: added.mission.clone().map(String::from), ..Subject::default() };
        let event_id = self.events.send(EventBody::EntryAdded { entry: added.clone() }, subject, Some(cause.id()));
        self.added_events.remember(&added.deployment, added.id, event_id);
        self.record_decisions(cause, &added, event_id);
        Ok(added)
    }

    /// Who the action is written as in the log, once its actor may take it.
    fn author_of(&self, actor: &Actor, action: &Action, subject: &Subject) -> Result<String, String> {
        match actor.kind {
            ActorKind::Admin => Ok(HUMAN.into()),
            ActorKind::Session => {
                let caller = actor.caller().ok_or("a session's action names its deployment and position")?;
                self.check_session_may_act(&caller, actor, action, subject)?;
                Ok(caller.position)
            }
            ActorKind::Legion => Ok(LEGION.into()),
            ActorKind::Remote => Err("only the admin, sessions and Legion take actions so far".into()),
        }
    }

    /// A session may only act within its own deployment, and only as its role allows.
    fn check_session_may_act(&self, caller: &Caller, actor: &Actor, action: &Action, subject: &Subject) -> Result<(), String> {
        let role = role_of_position(&caller.position);
        let Some(target_deployment) = session_action_targets(role, actor.via.as_ref(), action, subject)? else { return Ok(()) };
        let state = self.state.lock().unwrap();
        let (_, target) = state.find_deployment(target_deployment)?;
        let (_, own) = state.find_deployment(&caller.deployment)?;
        if target.id != own.id {
            return Err(format!("{} can only act in its own deployment ({})", caller.position, own.name));
        }
        Ok(())
    }

    fn take_action(self: &Arc<Self>, actor: &Actor, subject: &Subject, action: Action, cause: Cause) -> Result<Reply, String> {
        let author = self.author_of(actor, &action, subject)?;
        let folder = || named(&subject.folder, "folder");
        let deployment = || named(&subject.deployment, "deployment");
        let position = || named(&subject.position, "position");
        let part = || subject.part.ok_or("say which part: the subject has no part");
        let mission = || -> Result<MissionId, String> { self.resolve_mission(deployment()?, named(&subject.mission, "mission")?) };
        match action {
            Action::LegionPing {} => Ok(Reply::Pong { version: env!("CARGO_PKG_VERSION").into() }),
            Action::EventsWatch {} => Ok(Reply::Done),
            Action::FolderAdd {} => self.add_folder(folder()?),
            Action::FolderList {} => Ok(self.list_folders()),
            Action::FolderRemove {} => self.remove_folder(folder()?),
            Action::FolderRead {} => self.describe_folder(folder()?),
            Action::OperatorAdd { name, definition, limit } => self.add_operator_to_folder(folder()?, &name, &definition, limit),
            Action::OperatorRemove { name } => self.remove_operator_from_folder(folder()?, &name),
            Action::PipelineAdd { name, operators, in_order } => self.add_pipeline_to_folder(folder()?, &name, &operators, in_order),
            Action::SettingsSet { check, permission_mode } => self.set_folder_settings(folder()?, check, permission_mode),
            Action::OperatorSet { name, limit, model, permission_mode } => self.set_operator_settings(folder()?, &name, limit, model, permission_mode),
            Action::OperatorDefine { name, definition } => self.define_operator_in_folder(folder()?, &name, &definition),
            Action::PipelineEdit { name, text } => self.write_pipeline_in_folder(folder()?, &name, &text),
            Action::PipelineRemove { name } => self.remove_pipeline_from_folder(folder()?, &name),
            Action::DeploymentStart { pipeline, name } => self.start_deployment(folder()?, &pipeline, name, cause),
            Action::DeploymentList {} => Ok(self.list_deployments(subject.folder.as_deref())),
            Action::DeploymentClose {} => self.close_deployment(deployment()?, cause),
            Action::DeploymentRename { name } => self.rename_deployment(deployment()?, &name, cause),
            Action::DeploymentDelete {} => self.delete_deployment(deployment()?),
            Action::DeploymentReopen {} => self.reopen_deployment(deployment()?, cause),
            Action::DeploymentRepipe { pipeline } => self.repipe_deployment(deployment()?, &pipeline, cause),
            Action::MissionAdd { title, body } => self.add_mission(deployment()?, &title, &body, cause),
            Action::MissionList {} => self.list_missions(deployment()?),
            Action::MissionRead {} => self.read_mission(deployment()?, &mission()?),
            Action::MissionFinish {} => self.finish_mission(deployment()?, &mission()?, cause),
            Action::MissionDone { why } => self.mark_mission_done(deployment()?, &author, &mission()?, &why, cause),
            Action::MissionSplit { parts } => self.split_mission(deployment()?, &mission()?, &parts, cause),
            Action::PartFinish { note } => self.finish_part(deployment()?, &author, &mission()?, part()?, &note, cause),
            Action::SessionStart { prompt: Some(_), .. } if actor.kind != ActorKind::Legion => Err("only Legion sets a session's first prompt".into()),
            Action::SessionStart { operator, prompt } => {
                let deployment = deployment()?;
                let mission = subject.mission.as_deref().map(|key| self.resolve_mission(deployment, key)).transpose()?;
                let request = StartRequest { operator: &operator, mission: mission.as_ref(), part: subject.part, position: subject.position.as_deref(), starter: &author, first_prompt: prompt, cause };
                self.start_session_on(deployment, request)
            }
            Action::SessionStop {} => self.stop_session(deployment()?, position()?),
            Action::SessionList {} => self.list_sessions(subject.deployment.as_deref()),
            Action::SessionScreen {} => self.read_screen(deployment()?, position()?),
            Action::SessionKey { key } => self.press_key(deployment()?, position()?, &key),
            Action::SessionInput { text } => self.type_input(deployment()?, position()?, &text),
            // Legion's own entries, and the lines it relays from a session's harness, go in as written:
            // they already name the full mission and who they're for.
            Action::EntryPost { kind, to, text, answers } if actor.kind == ActorKind::Legion || is_harness_via(actor.via.as_ref()) => {
                let entry = NewEntry { kind, mission: subject.mission.clone(), to, text, answers };
                self.write_entry(cause, deployment()?, &author, entry).map(|entry| Reply::Entry { entry })
            }
            Action::SessionReport { activity, detail, addon_version, model, context_percent, final_answer } => {
                let caller = actor.caller().ok_or("a report comes from the session it's about")?;
                let report = ActivityReport { activity, detail, addon_version, model, context_percent, final_answer };
                self.apply_session_report(&caller, report, cause).map(|_| Reply::Done)
            }
            Action::EntryPost { kind, to, text, answers } => self.post_from_caller(deployment()?, &author, NewEntry { kind, mission: subject.mission.clone(), to, text, answers }, cause),
            Action::LogRead { filter } => {
                let deployment = deployment()?;
                let mission = filter.mission.as_ref().map(|key| self.resolve_mission(deployment, key)).transpose()?;
                self.read_log(deployment, &LogFilter { mission: mission.map(String::from), ..filter })
            }
            Action::ToolShare { file, summary } => self.share_tool(deployment()?, &author, &file, &summary, cause),
            Action::ToolboxRead { tool } => self.read_toolbox(deployment()?, tool.as_deref()),
            Action::CalloutAdd { text } => self.call_out(deployment()?, &author, &text, cause),
            Action::CalloutList {} => self.list_callouts(deployment()?),
            Action::ChannelOpen { port, key } => self.channels.open(port, key).map(|channels| Reply::Channels { channels }),
            Action::ChannelClose {} => self.channels.close().map(|channels| Reply::Channels { channels }),
            Action::ChannelSubscribe { address, key } => self.channels.subscribe(&address, &key).map(|channels| Reply::Channels { channels }),
            Action::ChannelUnsubscribe { address } => self.channels.unsubscribe(&address).map(|channels| Reply::Channels { channels }),
            Action::ChannelStatus {} => Ok(Reply::Channels { channels: self.channels.status() }),
            Action::ChannelDeployments {} => self.list_channel_deployments(deployment()?),
            Action::ChannelDescribe { text } => self.describe_on_channels(deployment()?, &text),
            Action::ChannelSend { to, text } => self.send_on_channels(deployment()?, &to, &text, cause),
            Action::ChannelSwitch { send, receive } => self.set_channel_switches(deployment()?, send, receive),
            Action::ChannelLog { limit } => Ok(Reply::ChannelLog { entries: self.channels.log(limit) }),
            unbuilt @ (Action::HooksTrust {} | Action::HooksStatus {}) => Err(format!("legiond doesn't take {} yet", unbuilt.name())),
        }
    }
}
