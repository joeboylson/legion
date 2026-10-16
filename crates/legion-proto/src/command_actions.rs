//! Today's `Command` as an action, and an event envelope as today's `Event`,
//! so the `legion` command, Legion's tools and the app keep working while
//! they move to envelopes. Goes with `Command` once nothing sends one.

use crate::{
    envelope::{Action, Envelope, EventBody, Subject},
    Body, Command, Event, NewEntry,
};

fn in_folder(folder: String) -> Subject {
    Subject { folder: Some(folder), ..Subject::default() }
}

fn in_deployment(deployment: String) -> Subject {
    Subject { deployment: Some(deployment), ..Subject::default() }
}

fn on_mission(deployment: String, mission: String) -> Subject {
    Subject { mission: Some(mission), ..in_deployment(deployment) }
}

fn at_position(deployment: String, position: String) -> Subject {
    Subject { position: Some(position), ..in_deployment(deployment) }
}

/// The action a command asks for, and what it's about.
pub fn action_from_command(command: Command) -> (Action, Subject) {
    match command {
        Command::Ping => (Action::LegionPing {}, Subject::default()),
        Command::Watch => (Action::EventsWatch {}, Subject::default()),
        Command::FolderAdd { path } => (Action::FolderAdd {}, in_folder(path)),
        Command::FolderList => (Action::FolderList {}, Subject::default()),
        Command::FolderRead { folder } => (Action::FolderRead {}, in_folder(folder)),
        Command::FolderRemove { folder } => (Action::FolderRemove {}, in_folder(folder)),
        Command::SettingsSet { folder, check, permission_mode } => (Action::SettingsSet { check, permission_mode }, in_folder(folder)),
        Command::OperatorAdd { folder, name, definition, limit } => (Action::OperatorAdd { name, definition, limit }, in_folder(folder)),
        Command::OperatorRemove { folder, name } => (Action::OperatorRemove { name }, in_folder(folder)),
        Command::OperatorSet { folder, name, limit, model, permission_mode } => (Action::OperatorSet { name, limit, model, permission_mode }, in_folder(folder)),
        Command::OperatorDefine { folder, name, definition } => (Action::OperatorDefine { name, definition }, in_folder(folder)),
        Command::PipelineAdd { folder, name, operators, in_order } => (Action::PipelineAdd { name, operators, in_order }, in_folder(folder)),
        Command::PipelineWrite { folder, name, text } => (Action::PipelineEdit { name, text }, in_folder(folder)),
        Command::PipelineRemove { folder, name } => (Action::PipelineRemove { name }, in_folder(folder)),
        Command::DeploymentStart { folder, pipeline, name } => (Action::DeploymentStart { pipeline, name }, in_folder(folder)),
        Command::DeploymentList { folder } => (Action::DeploymentList {}, Subject { folder, ..Subject::default() }),
        Command::DeploymentRename { deployment, name } => (Action::DeploymentRename { name }, in_deployment(deployment)),
        Command::DeploymentRepipe { deployment, pipeline } => (Action::DeploymentRepipe { pipeline }, in_deployment(deployment)),
        Command::DeploymentClose { deployment } => (Action::DeploymentClose {}, in_deployment(deployment)),
        Command::DeploymentReopen { deployment } => (Action::DeploymentReopen {}, in_deployment(deployment)),
        Command::DeploymentDelete { deployment } => (Action::DeploymentDelete {}, in_deployment(deployment)),
        Command::MissionAdd { deployment, title, body } => (Action::MissionAdd { title, body }, in_deployment(deployment)),
        Command::MissionList { deployment } => (Action::MissionList {}, in_deployment(deployment)),
        Command::MissionRead { deployment, mission } => (Action::MissionRead {}, on_mission(deployment, mission)),
        Command::MissionFinish { deployment, mission } => (Action::MissionFinish {}, on_mission(deployment, mission)),
        Command::MissionMarkDone { deployment, mission, why } => (Action::MissionDone { why }, on_mission(deployment, mission)),
        Command::MissionSplit { deployment, mission, parts } => (Action::MissionSplit { parts }, on_mission(deployment, mission)),
        Command::PartFinish { deployment, mission, part, note } => (Action::PartFinish { note }, Subject { part: Some(part), ..on_mission(deployment, mission) }),
        Command::SessionStart { deployment, operator, mission, part } => (Action::SessionStart { operator, prompt: None }, Subject { mission, part, ..in_deployment(deployment) }),
        Command::SessionStop { deployment, position } => (Action::SessionStop {}, at_position(deployment, position)),
        Command::SessionList { deployment } => (Action::SessionList {}, Subject { deployment, ..Subject::default() }),
        Command::Screen { deployment, position } => (Action::SessionScreen {}, at_position(deployment, position)),
        Command::Key { deployment, position, key } => (Action::SessionKey { key }, at_position(deployment, position)),
        Command::Input { deployment, position, text } => (Action::SessionInput { text }, at_position(deployment, position)),
        Command::Post { deployment, entry: NewEntry { kind, mission, to, text, answers } } => (Action::EntryPost { kind, to, text, answers }, Subject { mission, ..in_deployment(deployment) }),
        Command::Log { deployment, filter } => (Action::LogRead { filter }, in_deployment(deployment)),
        Command::ToolShare { deployment, file, summary } => (Action::ToolShare { file, summary }, in_deployment(deployment)),
        Command::ToolboxRead { deployment, tool } => (Action::ToolboxRead { tool }, in_deployment(deployment)),
        Command::Callout { deployment, text } => (Action::CalloutAdd { text }, in_deployment(deployment)),
        Command::CalloutList { deployment } => (Action::CalloutList {}, in_deployment(deployment)),
        Command::ChannelOpen { port, key } => (Action::ChannelOpen { port, key }, Subject::default()),
        Command::ChannelClose => (Action::ChannelClose {}, Subject::default()),
        Command::ChannelSubscribe { address, key } => (Action::ChannelSubscribe { address, key }, Subject::default()),
        Command::ChannelUnsubscribe { address } => (Action::ChannelUnsubscribe { address }, Subject::default()),
        Command::ChannelStatus => (Action::ChannelStatus {}, Subject::default()),
        Command::ChannelDeployments { deployment } => (Action::ChannelDeployments {}, in_deployment(deployment)),
        Command::ChannelDescribe { deployment, text } => (Action::ChannelDescribe { text }, in_deployment(deployment)),
        Command::ChannelSend { deployment, to, text } => (Action::ChannelSend { to, text }, in_deployment(deployment)),
        Command::ChannelLog { limit } => (Action::ChannelLog { limit }, Subject::default()),
        Command::ChannelSwitch { deployment, send, receive } => (Action::ChannelSwitch { send, receive }, in_deployment(deployment)),
    }
}

/// Today's event for an event envelope; none for what today's events can't say.
pub fn event_from_envelope(envelope: Envelope) -> Option<Event> {
    let Body::Event(event) = envelope.body else { return None };
    match event {
        EventBody::EntryAdded { entry } => Some(Event::Entry { entry }),
        EventBody::SessionChanged { session } => Some(Event::Session { session }),
        EventBody::ChannelsChanged { channels } => Some(Event::Channels { channels }),
        EventBody::ChannelLogged { entry } => Some(Event::ChannelLogged { entry }),
        EventBody::SetupChanged {} => envelope.subject.folder.map(|folder| Event::SetupChanged { folder }),
        EventBody::EntryDelivered { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{
        envelope::{ActionResult, Actor, Via},
        Activity, ChannelSwitch, Channels, Entry, EntryKind, LogFilter, Outcome, SessionInfo,
    };

    const ACTIONS_DOC: &str = include_str!("../../../docs/actions.md");
    /// A name's row in docs/actions.md starts with it in backticks.
    const ROW_START: &str = "| `";

    fn deployment() -> String {
        "d_4f2".into()
    }

    fn mission() -> String {
        "BNCD7Q".into()
    }

    fn folder() -> String {
        "/repo".into()
    }

    /// One of every command.
    fn every_command() -> Vec<Command> {
        let entry = NewEntry { kind: EntryKind::Handoff, mission: Some(mission()), to: Some("reviewer".into()), text: "ready".into(), answers: None };
        vec![
            Command::Ping,
            Command::Watch,
            Command::FolderAdd { path: folder() },
            Command::FolderList,
            Command::FolderRead { folder: folder() },
            Command::FolderRemove { folder: folder() },
            Command::SettingsSet { folder: folder(), check: Some("npm test".into()), permission_mode: None },
            Command::OperatorAdd { folder: folder(), name: "builder".into(), definition: "Builds.".into(), limit: Some(2) },
            Command::OperatorRemove { folder: folder(), name: "builder".into() },
            Command::OperatorSet { folder: folder(), name: "builder".into(), limit: None, model: Some("opus".into()), permission_mode: None },
            Command::OperatorDefine { folder: folder(), name: "builder".into(), definition: "Builds.".into() },
            Command::PipelineAdd { folder: folder(), name: "feature".into(), operators: vec!["builder".into()], in_order: true },
            Command::PipelineWrite { folder: folder(), name: "feature".into(), text: "builder -> done".into() },
            Command::PipelineRemove { folder: folder(), name: "feature".into() },
            Command::DeploymentStart { folder: folder(), pipeline: "feature".into(), name: None },
            Command::DeploymentList { folder: None },
            Command::DeploymentRename { deployment: deployment(), name: "main".into() },
            Command::DeploymentRepipe { deployment: deployment(), pipeline: "none".into() },
            Command::DeploymentClose { deployment: deployment() },
            Command::DeploymentReopen { deployment: deployment() },
            Command::DeploymentDelete { deployment: deployment() },
            Command::MissionAdd { deployment: deployment(), title: "t".into(), body: "b".into() },
            Command::MissionList { deployment: deployment() },
            Command::MissionRead { deployment: deployment(), mission: mission() },
            Command::MissionFinish { deployment: deployment(), mission: mission() },
            Command::MissionMarkDone { deployment: deployment(), mission: mission(), why: "checked".into() },
            Command::MissionSplit { deployment: deployment(), mission: mission(), parts: vec!["a".into(), "b".into()] },
            Command::PartFinish { deployment: deployment(), mission: mission(), part: 2, note: "merged".into() },
            Command::SessionStart { deployment: deployment(), operator: "builder".into(), mission: Some(mission()), part: Some(1) },
            Command::SessionStop { deployment: deployment(), position: "builder".into() },
            Command::SessionList { deployment: Some(deployment()) },
            Command::Screen { deployment: deployment(), position: "builder".into() },
            Command::Key { deployment: deployment(), position: "builder".into(), key: "enter".into() },
            Command::Input { deployment: deployment(), position: "builder".into(), text: "y".into() },
            Command::Post { deployment: deployment(), entry },
            Command::Log { deployment: deployment(), filter: LogFilter::default() },
            Command::ToolShare { deployment: deployment(), file: "tool.sh".into(), summary: "s".into() },
            Command::ToolboxRead { deployment: deployment(), tool: None },
            Command::Callout { deployment: deployment(), text: "heads up".into() },
            Command::CalloutList { deployment: deployment() },
            Command::ChannelOpen { port: 4620, key: None },
            Command::ChannelClose,
            Command::ChannelSubscribe { address: "host:4620".into(), key: "k".into() },
            Command::ChannelUnsubscribe { address: "host:4620".into() },
            Command::ChannelStatus,
            Command::ChannelDeployments { deployment: deployment() },
            Command::ChannelDescribe { deployment: deployment(), text: "we build".into() },
            Command::ChannelSend { deployment: deployment(), to: "m/d".into(), text: "hi".into() },
            Command::ChannelLog { limit: 10 },
            Command::ChannelSwitch { deployment: deployment(), send: Some(ChannelSwitch::Free), receive: None },
        ]
    }

    /// The names later work takes, which no command sends yet.
    fn actions_no_command_sends() -> Vec<Action> {
        let report = Action::SessionReport { activity: Activity::Idle, detail: None, addon_version: None, model: None, context_percent: None, final_answer: None };
        vec![report, Action::HooksTrust {}, Action::HooksStatus {}]
    }

    fn sample_entry() -> Entry {
        Entry { id: 1, deployment: deployment(), at_ms: 0, mission: None, from: "admin".into(), to: None, kind: EntryKind::Note, text: "n".into(), answers: None }
    }

    fn sample_session() -> SessionInfo {
        SessionInfo { deployment: deployment(), position: "builder".into(), mission: None, activity: Activity::Idle, can_see_state: true, detail: None, is_stuck_starting: false, model: None, context_percent: None, part: None }
    }

    fn every_event() -> Vec<EventBody> {
        let channel_entry = crate::ChannelLogEntry { id: 1, at_ms: 0, kind: crate::ChannelLogKind::Sent, machine: None, from: None, to: None, text: "t".into() };
        vec![
            EventBody::EntryAdded { entry: sample_entry() },
            EventBody::EntryDelivered { entry: sample_entry() },
            EventBody::SessionChanged { session: sample_session() },
            EventBody::ChannelsChanged { channels: Channels::default() },
            EventBody::ChannelLogged { entry: channel_entry },
            EventBody::SetupChanged {},
        ]
    }

    fn documented_names() -> BTreeSet<String> {
        ACTIONS_DOC
            .lines()
            .filter_map(|line| line.strip_prefix(ROW_START)?.split('`').next().map(str::to_string))
            .collect()
    }

    fn envelope_of(body: Body, subject: Subject) -> Envelope {
        Envelope::new(Actor::from_caller(None, Via::Cli), subject, body)
    }

    #[test]
    fn every_command_becomes_its_own_documented_action() {
        let documented = documented_names();
        let names: Vec<String> = every_command().into_iter().map(|command| action_from_command(command).0.name()).collect();
        names.iter().for_each(|name| assert!(documented.contains(name), "{name} isn't in docs/actions.md"));
        let distinct: BTreeSet<&String> = names.iter().collect();
        assert_eq!(distinct.len(), names.len(), "two commands share a name");
    }

    #[test]
    fn docs_actions_lists_every_name_and_no_other() {
        let action_names = every_command().into_iter().map(|command| action_from_command(command).0).chain(actions_no_command_sends()).map(|action| action.name());
        let event_names = every_event().into_iter().map(|event| event.name());
        let every_name: BTreeSet<String> = action_names.chain(event_names).collect();
        assert_eq!(documented_names(), every_name);
    }

    #[test]
    fn names_are_noun_dot_verb() {
        documented_names().iter().for_each(|name| {
            let parts: Vec<&str> = name.split('.').collect();
            assert!(parts.len() == 2 && parts.iter().all(|part| !part.is_empty() && part.chars().all(|letter| letter.is_ascii_lowercase())), "{name}");
        });
    }

    #[test]
    fn ids_go_in_the_subject() {
        let (_, finish) = action_from_command(Command::MissionFinish { deployment: deployment(), mission: mission() });
        assert_eq!(finish, Subject { deployment: Some(deployment()), mission: Some(mission()), ..Subject::default() });
        let (post, post_subject) = action_from_command(Command::Post { deployment: deployment(), entry: NewEntry { kind: EntryKind::Note, mission: Some(mission()), to: None, text: "n".into(), answers: None } });
        assert_eq!(post_subject.mission, Some(mission()));
        assert_eq!(serde_json::to_value(&post).unwrap()["data"], serde_json::json!({ "kind": "note", "to": null, "text": "n", "answers": null }));
        let (_, part) = action_from_command(Command::PartFinish { deployment: deployment(), mission: mission(), part: 2, note: String::new() });
        assert_eq!((part.mission, part.part), (Some(mission()), Some(2)));
        let (_, stop) = action_from_command(Command::SessionStop { deployment: deployment(), position: "builder".into() });
        assert_eq!(stop.position.as_deref(), Some("builder"));
        let (_, folder_subject) = action_from_command(Command::OperatorAdd { folder: folder(), name: "n".into(), definition: "d".into(), limit: None });
        assert_eq!(folder_subject, Subject { folder: Some(folder()), ..Subject::default() });
    }

    #[test]
    fn every_envelope_survives_a_json_round_trip() {
        let actions = every_command().into_iter().map(action_from_command).chain(actions_no_command_sends().into_iter().map(|action| (action, Subject::default()))).map(|(action, subject)| envelope_of(Body::Action(action), subject));
        let events = every_event().into_iter().map(|event| envelope_of(Body::Event(event), Subject::default()));
        let result = envelope_of(Body::Result(ActionResult { name: "legion.ping".into(), reply_to: None, outcome: Outcome::Error("e".into()) }), Subject::default());
        actions.chain(events).chain(std::iter::once(result)).for_each(|envelope| {
            let json = serde_json::to_value(&envelope).unwrap();
            let read_back: Envelope = serde_json::from_value(json.clone()).unwrap_or_else(|error| panic!("{json}: {error}"));
            assert_eq!(serde_json::to_value(read_back).unwrap(), json);
        });
    }

    #[test]
    fn an_event_envelope_reads_as_todays_event() {
        let entry = envelope_of(Body::Event(EventBody::EntryAdded { entry: sample_entry() }), Subject::default());
        assert!(matches!(event_from_envelope(entry), Some(Event::Entry { .. })));
        let setup = envelope_of(Body::Event(EventBody::SetupChanged {}), Subject { folder: Some(folder()), ..Subject::default() });
        assert!(matches!(event_from_envelope(setup), Some(Event::SetupChanged { folder }) if folder == "/repo"));
        let delivered = envelope_of(Body::Event(EventBody::EntryDelivered { entry: sample_entry() }), Subject::default());
        assert!(event_from_envelope(delivered).is_none());
        let action = envelope_of(Body::Action(Action::LegionPing {}), Subject::default());
        assert!(event_from_envelope(action).is_none());
    }
}
