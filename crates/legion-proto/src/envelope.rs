//! The envelope: one shape for every action, result and event, so hooks and
//! adapters can read anything Legion does the same way. docs/hooks.md says
//! why; docs/actions.md lists every name.

use std::{
    fmt,
    sync::{LazyLock, Mutex},
};

use serde::{Deserialize, Serialize};
use ulid::{Generator, Ulid};

use crate::{Activity, Caller, ChannelLogEntry, ChannelSwitch, Channels, Decision, Entry, EntryKind, Judgment, LogFilter, Outcome, SessionInfo};

pub const ENVELOPE_VERSION: u32 = 1;

/// Where an action's name is in its JSON, beside its `data`.
const NAME_FIELD: &str = "name";

/// Joins a `via` that names an adapter or hook to its name: `channel:tcp`.
const VIA_SEPARATOR: char = ':';
const VIA_CLI: &str = "cli";
const VIA_APP: &str = "app";
const VIA_MCP: &str = "mcp";
const VIA_ADDON: &str = "addon";
const VIA_WEB: &str = "web";
const VIA_OPENCODE: &str = "opencode";
const VIA_CHANNEL: &str = "channel";
const VIA_HOOK: &str = "hook";
const VIA_CONTROL: &str = "control";

/// One generator for the process, so two envelopes made in the same
/// millisecond still sort in the order they were made.
static ENVELOPE_ID_GENERATOR: LazyLock<Mutex<Generator>> = LazyLock::new(|| Mutex::new(Generator::new()));

/// A new envelope ID, later than every one this process made before.
pub fn new_envelope_id() -> Ulid {
    let mut generator = ENVELOPE_ID_GENERATOR.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Only fails when one millisecond has used up 2^80 IDs; a fresh one is still unique, just not in order.
    generator.generate().unwrap_or_else(|_| Ulid::new())
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Envelope {
    pub v: u32,
    /// Unique and sortable; a repeat of an action's ID is the same call asked again.
    #[cfg_attr(feature = "typescript", ts(type = "string"))]
    pub id: Ulid,
    /// Milliseconds since 1970.
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub at: i64,
    pub actor: Actor,
    #[serde(default)]
    pub subject: Subject,
    /// The envelope that led to this one, if any.
    #[serde(default)]
    #[cfg_attr(feature = "typescript", ts(type = "string | null"))]
    pub cause: Option<Ulid>,
    #[serde(flatten)]
    pub body: Body,
}

impl Envelope {
    pub fn new(actor: Actor, subject: Subject, body: Body) -> Envelope {
        let id = new_envelope_id();
        let at = i64::try_from(id.timestamp_ms()).unwrap_or(i64::MAX);
        Envelope { v: ENVELOPE_VERSION, id, at, actor, subject, cause: None, body }
    }
}

/// What the envelope carries: its `type`, and for an action or an event its
/// `name` and `data`.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Body {
    Action(Action),
    Result(ActionResult),
    Event(EventBody),
}

impl Body {
    pub fn name(&self) -> String {
        match self {
            Body::Action(action) => action.name(),
            Body::Result(result) => result.name.clone(),
            Body::Event(event) => event.name(),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Body::Action(_) => "action",
            Body::Result(_) => "result",
            Body::Event(_) => "event",
        }
    }
}

/// How an action went: today's reply as `ok`, or the error.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ActionResult {
    /// The action's name.
    pub name: String,
    /// The action's ID; none only when its envelope couldn't be read.
    #[cfg_attr(feature = "typescript", ts(type = "string | null"))]
    pub reply_to: Option<Ulid>,
    pub outcome: Outcome,
}

/// Who did it.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Actor {
    pub kind: ActorKind,
    /// The machine it happened on; legiond sets it on what reaches it.
    #[serde(default)]
    pub machine: Option<String>,
    /// For a session: the deployment and position it speaks for.
    #[serde(default)]
    pub deployment: Option<String>,
    #[serde(default)]
    pub position: Option<String>,
    /// How it reached legiond; none for what Legion does on its own.
    #[serde(default)]
    pub via: Option<Via>,
}

impl Actor {
    /// The admin, or the session `caller` names.
    pub fn from_caller(caller: Option<Caller>, via: Via) -> Actor {
        match caller {
            Some(Caller { deployment, position }) => Actor { kind: ActorKind::Session, machine: None, deployment: Some(deployment), position: Some(position), via: Some(via) },
            None => Actor { kind: ActorKind::Admin, machine: None, deployment: None, position: None, via: Some(via) },
        }
    }

    /// Legion itself on `machine`: what its events and results come from.
    pub fn legion(machine: &str) -> Actor {
        Actor { kind: ActorKind::Legion, machine: Some(machine.to_string()), deployment: None, position: None, via: None }
    }

    /// The session it speaks for, when it is one that names both.
    pub fn caller(&self) -> Option<Caller> {
        let is_session = self.kind == ActorKind::Session;
        let deployment = self.deployment.clone()?;
        let position = self.position.clone()?;
        is_session.then_some(Caller { deployment, position })
    }
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Admin,
    Session,
    Legion,
    /// Another machine, over a channel.
    Remote,
}

/// How an action reached legiond. Written as one string: `cli`, or
/// `channel:tcp` for one that names its adapter or hook.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export, type = "\"cli\" | \"app\" | \"mcp\" | \"addon\" | \"web\" | \"opencode\" | `channel:${string}` | `hook:${string}` | `control:${string}`"))]
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Hash)]
#[serde(try_from = "String", into = "String")]
pub enum Via {
    Cli,
    App,
    Mcp,
    Addon,
    Web,
    Opencode,
    /// From another machine, through this adapter.
    Channel(String),
    /// Run by this hook.
    Hook(String),
    /// A control adapter giving a deployment work, such as missions dropped in a folder.
    Control(String),
}

impl fmt::Display for Via {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Via::Cli => formatter.write_str(VIA_CLI),
            Via::App => formatter.write_str(VIA_APP),
            Via::Mcp => formatter.write_str(VIA_MCP),
            Via::Addon => formatter.write_str(VIA_ADDON),
            Via::Web => formatter.write_str(VIA_WEB),
            Via::Opencode => formatter.write_str(VIA_OPENCODE),
            Via::Channel(adapter) => write!(formatter, "{VIA_CHANNEL}{VIA_SEPARATOR}{adapter}"),
            Via::Hook(hook) => write!(formatter, "{VIA_HOOK}{VIA_SEPARATOR}{hook}"),
            Via::Control(adapter) => write!(formatter, "{VIA_CONTROL}{VIA_SEPARATOR}{adapter}"),
        }
    }
}

impl From<Via> for String {
    fn from(via: Via) -> String {
        via.to_string()
    }
}

impl TryFrom<String> for Via {
    type Error = String;

    fn try_from(text: String) -> Result<Via, String> {
        let unknown = || format!("unknown via {text:?}");
        match text.split_once(VIA_SEPARATOR) {
            Some((_, "")) => Err(unknown()),
            Some((VIA_CHANNEL, adapter)) => Ok(Via::Channel(adapter.to_string())),
            Some((VIA_HOOK, hook)) => Ok(Via::Hook(hook.to_string())),
            Some((VIA_CONTROL, adapter)) => Ok(Via::Control(adapter.to_string())),
            Some(_) => Err(unknown()),
            None => match text.as_str() {
                VIA_CLI => Ok(Via::Cli),
                VIA_APP => Ok(Via::App),
                VIA_MCP => Ok(Via::Mcp),
                VIA_ADDON => Ok(Via::Addon),
                VIA_WEB => Ok(Via::Web),
                VIA_OPENCODE => Ok(Via::Opencode),
                _ => Err(unknown()),
            },
        }
    }
}

/// What it's about; hooks match on these.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Subject {
    /// A folder's path or name.
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub deployment: Option<String>,
    /// The mission's ID, or enough of its end to name one.
    #[serde(default)]
    pub mission: Option<String>,
    #[serde(default)]
    pub part: Option<u32>,
    #[serde(default)]
    pub position: Option<String>,
}

impl Subject {
    pub fn in_folder(folder: impl Into<String>) -> Subject {
        Subject { folder: Some(folder.into()), ..Subject::default() }
    }

    pub fn in_deployment(deployment: impl Into<String>) -> Subject {
        Subject { deployment: Some(deployment.into()), ..Subject::default() }
    }

    pub fn on_mission(self, mission: impl Into<String>) -> Subject {
        Subject { mission: Some(mission.into()), ..self }
    }

    pub fn on_part(self, part: u32) -> Subject {
        Subject { part: Some(part), ..self }
    }

    pub fn at_position(self, position: impl Into<String>) -> Subject {
        Subject { position: Some(position.into()), ..self }
    }
}

/// The name a value of an adjacently tagged enum serializes under.
fn serialized_name(value: &impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|json| json.get(NAME_FIELD)?.as_str().map(str::to_string))
        .expect("actions and events always serialize with their name")
}

/// Everything legiond can be asked to do: `noun.verb`, with the action's own
/// fields as `data`. The IDs it's about go in the envelope's `subject`.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "name", content = "data")]
pub enum Action {
    #[serde(rename = "legion.ping")]
    LegionPing {},
    /// Sends events from now on, for as long as the connection stays open.
    #[serde(rename = "events.watch")]
    EventsWatch {},
    /// Adds the folder `subject.folder` names by its path, setting up `.legion/` in it if it has none.
    #[serde(rename = "folder.add")]
    FolderAdd {},
    #[serde(rename = "folder.list")]
    FolderList {},
    #[serde(rename = "folder.read")]
    FolderRead {},
    #[serde(rename = "folder.remove")]
    FolderRemove {},
    /// The folder's check command (empty takes it away) and its sessions' permission mode.
    #[serde(rename = "settings.set")]
    SettingsSet { check: Option<String>, permission_mode: Option<String> },
    #[serde(rename = "operator.add")]
    OperatorAdd { name: String, definition: String, limit: Option<u32> },
    #[serde(rename = "operator.remove")]
    OperatorRemove { name: String },
    /// An operator's copies, model ("default" takes it away) and permission mode.
    #[serde(rename = "operator.set")]
    OperatorSet { name: String, limit: Option<u32>, model: Option<String>, permission_mode: Option<String> },
    /// Replaces what an operator does: its definition.md.
    #[serde(rename = "operator.define")]
    OperatorDefine { name: String, definition: String },
    #[serde(rename = "pipeline.add")]
    PipelineAdd { name: String, operators: Vec<String>, in_order: bool },
    /// Replaces a pipeline's file, once it reads as a pipeline the folder can run.
    #[serde(rename = "pipeline.edit")]
    PipelineEdit { name: String, text: String },
    #[serde(rename = "pipeline.remove")]
    PipelineRemove { name: String },
    #[serde(rename = "deployment.start")]
    DeploymentStart { pipeline: String, name: Option<String> },
    #[serde(rename = "deployment.list")]
    DeploymentList {},
    #[serde(rename = "deployment.rename")]
    DeploymentRename { name: String },
    /// Moves an open deployment to another pipeline (`none` for no pipeline).
    #[serde(rename = "deployment.repipe")]
    DeploymentRepipe { pipeline: String },
    #[serde(rename = "deployment.close")]
    DeploymentClose {},
    #[serde(rename = "deployment.reopen")]
    DeploymentReopen {},
    #[serde(rename = "deployment.delete")]
    DeploymentDelete {},
    #[serde(rename = "mission.add")]
    MissionAdd { title: String, body: String },
    #[serde(rename = "mission.list")]
    MissionList {},
    #[serde(rename = "mission.read")]
    MissionRead {},
    #[serde(rename = "mission.finish")]
    MissionFinish {},
    /// Marks a mission done on someone else's behalf, then finishes it.
    #[serde(rename = "mission.done")]
    MissionDone { why: String },
    #[serde(rename = "mission.split")]
    MissionSplit { parts: Vec<String> },
    #[serde(rename = "part.finish")]
    PartFinish { note: String },
    /// Starts an operator, or the commander; `subject.mission` and `subject.part` say on what,
    /// and `subject.position` the name to take when it's free.
    #[serde(rename = "session.start")]
    SessionStart {
        operator: String,
        /// Replaces the usual first prompt, as when Legion starts a session again. Only Legion sets it.
        #[serde(default)]
        prompt: Option<String>,
    },
    #[serde(rename = "session.stop")]
    SessionStop {},
    #[serde(rename = "session.list")]
    SessionList {},
    #[serde(rename = "session.screen")]
    SessionScreen {},
    #[serde(rename = "session.key")]
    SessionKey { key: String },
    /// Types straight into a session's terminal.
    #[serde(rename = "session.input")]
    SessionInput { text: String },
    /// What a session says about itself: the add-on's or OpenCode's report.
    #[serde(rename = "session.report")]
    SessionReport { activity: Activity, detail: Option<String>, addon_version: Option<String>, model: Option<String>, context_percent: Option<u8>, final_answer: Option<String> },
    /// Adds an entry to the deployment log; `subject.mission` is its mission.
    #[serde(rename = "entry.post")]
    EntryPost {
        kind: EntryKind,
        #[serde(default)]
        to: Option<String>,
        text: String,
        /// For an answer: the question entry it answers.
        #[serde(default)]
        #[cfg_attr(feature = "typescript", ts(type = "number | null"))]
        answers: Option<i64>,
    },
    #[serde(rename = "log.read")]
    LogRead { filter: LogFilter },
    #[serde(rename = "tool.share")]
    ToolShare { file: String, summary: String },
    /// The folder's shared tools, or one tool's text when `tool` names it.
    #[serde(rename = "toolbox.read")]
    ToolboxRead { tool: Option<String> },
    #[serde(rename = "callout.add")]
    CalloutAdd { text: String },
    #[serde(rename = "callout.list")]
    CalloutList {},
    #[serde(rename = "channel.open")]
    ChannelOpen { port: u16, key: Option<String> },
    #[serde(rename = "channel.close")]
    ChannelClose {},
    #[serde(rename = "channel.subscribe")]
    ChannelSubscribe { address: String, key: String },
    #[serde(rename = "channel.unsubscribe")]
    ChannelUnsubscribe { address: String },
    #[serde(rename = "channel.status")]
    ChannelStatus {},
    #[serde(rename = "channel.deployments")]
    ChannelDeployments {},
    #[serde(rename = "channel.describe")]
    ChannelDescribe { text: String },
    #[serde(rename = "channel.send")]
    ChannelSend { to: String, text: String },
    #[serde(rename = "channel.log")]
    ChannelLog { limit: u32 },
    #[serde(rename = "channel.switch")]
    ChannelSwitch { send: Option<ChannelSwitch>, receive: Option<ChannelSwitch> },
    /// Trusts `subject.folder`'s hooks.json as it is now. Not taken yet.
    #[serde(rename = "hooks.trust")]
    HooksTrust {},
    /// Each hook's place, and whether it's stuck. Not taken yet.
    #[serde(rename = "hooks.status")]
    HooksStatus {},
}

impl Action {
    pub fn name(&self) -> String {
        serialized_name(self)
    }

    /// Only looks, changing nothing: a repeat can simply run again, and a
    /// screen or a log can be large, so a read's result isn't kept.
    pub fn is_read(&self) -> bool {
        matches!(
            self,
            Action::LegionPing {}
                | Action::EventsWatch {}
                | Action::FolderList {}
                | Action::FolderRead {}
                | Action::DeploymentList {}
                | Action::MissionList {}
                | Action::MissionRead {}
                | Action::SessionList {}
                | Action::SessionScreen {}
                | Action::LogRead { .. }
                | Action::ToolboxRead { .. }
                | Action::CalloutList {}
                | Action::ChannelStatus {}
                | Action::ChannelDeployments {}
                | Action::ChannelLog { .. }
                | Action::HooksStatus {}
        )
    }
}

/// What happened, in the past tense.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "name", content = "data")]
pub enum EventBody {
    #[serde(rename = "entry.added")]
    EntryAdded { entry: Entry },
    /// An entry was handed to the session `subject.position` names.
    #[serde(rename = "entry.delivered")]
    EntryDelivered { entry: Entry },
    #[serde(rename = "session.changed")]
    SessionChanged { session: SessionInfo },
    /// One opened or closed, or an end came or went.
    #[serde(rename = "channels.changed")]
    ChannelsChanged { channels: Channels },
    #[serde(rename = "channel.logged")]
    ChannelLogged { entry: ChannelLogEntry },
    /// `subject.folder`'s `.legion/` setup was edited outside Legion.
    #[serde(rename = "setup.changed")]
    SetupChanged {},
    /// A choice made on `subject.mission`; its `cause` is the action that carried it.
    #[serde(rename = "decision.made")]
    DecisionMade { decision: Decision },
    /// How an earlier decision turned out; its `cause` is that decision's event.
    #[serde(rename = "decision.judged")]
    DecisionJudged { judgment: Judgment },
}

impl EventBody {
    pub fn name(&self) -> String {
        serialized_name(self)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{Decider, DecisionKind, DecisionOption, HandoffSituation, JudgmentReason};

    fn round_trip_json(envelope: &Envelope) -> serde_json::Value {
        let text = serde_json::to_string(envelope).unwrap();
        serde_json::to_value(serde_json::from_str::<Envelope>(&text).unwrap()).unwrap()
    }

    fn admin_action(action: Action, subject: Subject) -> Envelope {
        Envelope::new(Actor::from_caller(None, Via::Cli), subject, Body::Action(action))
    }

    #[test]
    fn an_action_is_tagged_by_type_and_name_with_its_fields_as_data() {
        let subject = Subject { deployment: Some("d_4f2".into()), ..Subject::default() };
        let envelope = admin_action(Action::MissionAdd { title: "t".into(), body: "b".into() }, subject);
        let json = serde_json::to_value(&envelope).unwrap();
        assert_eq!(json["v"], ENVELOPE_VERSION);
        assert_eq!(json["type"], "action");
        assert_eq!(json["name"], "mission.add");
        assert_eq!(json["data"], serde_json::json!({ "title": "t", "body": "b" }));
        assert_eq!(json["subject"]["deployment"], "d_4f2");
        assert_eq!(json["actor"]["kind"], "admin");
        assert_eq!(json["actor"]["via"], "cli");
        assert_eq!(round_trip_json(&envelope), json);
    }

    #[test]
    fn a_result_and_an_event_survive_a_round_trip() {
        let action = admin_action(Action::LegionPing {}, Subject::default());
        let result = Envelope::new(
            Actor::legion("joes-mbp"),
            Subject::default(),
            Body::Result(ActionResult { name: "legion.ping".into(), reply_to: Some(action.id), outcome: Outcome::Ok(crate::Reply::Pong { version: "1".into() }) }),
        );
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["type"], "result");
        assert_eq!(json["reply_to"], action.id.to_string());
        assert_eq!(json["outcome"]["ok"]["type"], "pong");
        assert_eq!(round_trip_json(&result), json);

        let event = Envelope::new(Actor::legion("joes-mbp"), Subject { folder: Some("/repo".into()), ..Subject::default() }, Body::Event(EventBody::SetupChanged {}));
        let event_json = serde_json::to_value(&event).unwrap();
        assert_eq!((event_json["type"].as_str(), event_json["name"].as_str()), (Some("event"), Some("setup.changed")));
        assert_eq!(round_trip_json(&event), event_json);
    }

    #[test]
    fn an_error_outcome_is_its_text() {
        let error = Body::Result(ActionResult { name: "mission.finish".into(), reply_to: None, outcome: Outcome::Error("no deployment".into()) });
        let json = serde_json::to_value(Envelope::new(Actor::legion("m"), Subject::default(), error)).unwrap();
        assert_eq!(json["outcome"], serde_json::json!({ "error": "no deployment" }));
        assert!(json["reply_to"].is_null());
    }

    /// docs/hooks.md's envelope, with a real ID and a mission's ID for its number.
    const DOC_ENVELOPE: &str = r#"{
      "v": 1,
      "id": "01JA2B3C4D5E6F7G8H9JKMNPQR",
      "at": 1760450000000,
      "type": "action",
      "name": "mission.finish",
      "actor": { "kind": "admin", "machine": "joes-mbp", "deployment": null, "position": null, "via": "app" },
      "subject": { "folder": null, "deployment": "d_4f2", "mission": "01JA2B3C4D5E6F7G8H9JBNCD7Q", "part": null, "position": null },
      "data": { },
      "cause": "01JA1B3C4D5E6F7G8H9JKMNPQR",
      "reply_to": null,
      "outcome": null
    }"#;

    const DOC_HANDOFF: &str = r#"{ "v": 1, "id": "01JA2B3C4D5E6F7G8H9JKMNPQS", "at": 1760450000000,
      "type": "action", "name": "entry.post",
      "actor": { "kind": "session", "deployment": "d_4f2", "position": "builder", "via": "mcp" },
      "subject": { "deployment": "d_4f2", "mission": "01JA2B3C4D5E6F7G8H9JBNCD7Q" },
      "data": { "kind": "handoff", "to": "reviewer", "text": "Ready for review on mission/BNCD7Q" } }"#;

    #[test]
    fn the_docs_examples_parse() {
        let envelope: Envelope = serde_json::from_str(DOC_ENVELOPE).unwrap();
        assert!(matches!(envelope.body, Body::Action(Action::MissionFinish {})));
        assert_eq!(envelope.actor.via, Some(Via::App));
        assert_eq!(envelope.subject.mission.as_deref(), Some("01JA2B3C4D5E6F7G8H9JBNCD7Q"));
        assert!(envelope.cause.is_some());

        let handoff: Envelope = serde_json::from_str(DOC_HANDOFF).unwrap();
        assert!(matches!(handoff.body, Body::Action(Action::EntryPost { kind: EntryKind::Handoff, ref to, .. }) if to.as_deref() == Some("reviewer")));
        assert_eq!(handoff.actor.caller(), Some(Caller { deployment: "d_4f2".into(), position: "builder".into() }));
    }

    #[test]
    fn an_unknown_name_or_a_missing_type_is_refused() {
        let unknown = DOC_ENVELOPE.replace("mission.finish", "mission.explode");
        assert!(serde_json::from_str::<Envelope>(&unknown).unwrap_err().to_string().contains("mission.explode"));
        let untyped = DOC_ENVELOPE.replace(r#""type": "action","#, "");
        assert!(serde_json::from_str::<Envelope>(&untyped).is_err());
    }

    #[test]
    fn a_ulid_made_later_sorts_after_one_made_earlier() {
        let made: Vec<Ulid> = (0..100).map(|_| new_envelope_id()).collect();
        assert!(made.windows(2).all(|pair| pair[0] < pair[1]));
        let earlier = Envelope::new(Actor::legion("m"), Subject::default(), Body::Event(EventBody::SetupChanged {}));
        let later = Envelope::new(Actor::legion("m"), Subject::default(), Body::Event(EventBody::SetupChanged {}));
        assert!(earlier.id.to_string() < later.id.to_string());
        assert!(earlier.at <= later.at);
    }

    #[test]
    fn via_reads_and_writes_as_one_string() {
        let every_via = [Via::Cli, Via::App, Via::Mcp, Via::Addon, Via::Web, Via::Opencode, Via::Channel("tcp".into()), Via::Hook("check-ci".into()), Via::Control("folder".into())];
        every_via.into_iter().for_each(|via| {
            let text = via.to_string();
            assert_eq!(Via::try_from(text.clone()), Ok(via));
            assert_eq!(serde_json::to_value(Via::try_from(text.clone()).unwrap()).unwrap(), text);
        });
        assert_eq!(Via::Channel("tcp".into()).to_string(), "channel:tcp");
        ["", "telnet", "channel:", "pigeon:coop"].into_iter().for_each(|text| assert!(Via::try_from(text.to_string()).is_err(), "{text}"));
    }

    #[test]
    fn reads_change_nothing_and_say_so() {
        let reads = [Action::SessionScreen {}, Action::LogRead { filter: LogFilter::default() }, Action::MissionList {}, Action::LegionPing {}];
        assert!(reads.iter().all(Action::is_read));
        let changes = [Action::MissionAdd { title: "t".into(), body: "b".into() }, Action::SessionKey { key: "enter".into() }, Action::MissionFinish {}];
        assert!(!changes.iter().any(Action::is_read));
    }

    const ACTIONS_DOC: &str = include_str!("../../../docs/actions.md");
    /// A name's row in docs/actions.md starts with it in backticks.
    const ROW_START: &str = "| `";

    /// One of every action, each with what it's about.
    fn every_action() -> Vec<(Action, Subject)> {
        let deployment = || Subject::in_deployment("d_4f2");
        let mission = || deployment().on_mission("BNCD7Q");
        let position = || deployment().at_position("builder");
        let folder = || Subject::in_folder("/repo");
        let report = Action::SessionReport { activity: Activity::Idle, detail: None, addon_version: None, model: None, context_percent: None, final_answer: None };
        let handoff = Action::EntryPost { kind: EntryKind::Handoff, to: Some("reviewer".into()), text: "ready".into(), answers: None };
        vec![
            (Action::LegionPing {}, Subject::default()),
            (Action::EventsWatch {}, Subject::default()),
            (Action::FolderAdd {}, folder()),
            (Action::FolderList {}, Subject::default()),
            (Action::FolderRead {}, folder()),
            (Action::FolderRemove {}, folder()),
            (Action::SettingsSet { check: Some("npm test".into()), permission_mode: None }, folder()),
            (Action::OperatorAdd { name: "builder".into(), definition: "Builds.".into(), limit: Some(2) }, folder()),
            (Action::OperatorRemove { name: "builder".into() }, folder()),
            (Action::OperatorSet { name: "builder".into(), limit: None, model: Some("opus".into()), permission_mode: None }, folder()),
            (Action::OperatorDefine { name: "builder".into(), definition: "Builds.".into() }, folder()),
            (Action::PipelineAdd { name: "feature".into(), operators: vec!["builder".into()], in_order: true }, folder()),
            (Action::PipelineEdit { name: "feature".into(), text: "builder -> done".into() }, folder()),
            (Action::PipelineRemove { name: "feature".into() }, folder()),
            (Action::DeploymentStart { pipeline: "feature".into(), name: None }, folder()),
            (Action::DeploymentList {}, Subject::default()),
            (Action::DeploymentRename { name: "main".into() }, deployment()),
            (Action::DeploymentRepipe { pipeline: "none".into() }, deployment()),
            (Action::DeploymentClose {}, deployment()),
            (Action::DeploymentReopen {}, deployment()),
            (Action::DeploymentDelete {}, deployment()),
            (Action::MissionAdd { title: "t".into(), body: "b".into() }, deployment()),
            (Action::MissionList {}, deployment()),
            (Action::MissionRead {}, mission()),
            (Action::MissionFinish {}, mission()),
            (Action::MissionDone { why: "checked".into() }, mission()),
            (Action::MissionSplit { parts: vec!["a".into(), "b".into()] }, mission()),
            (Action::PartFinish { note: "merged".into() }, mission().on_part(2)),
            (Action::SessionStart { operator: "builder".into(), prompt: None }, mission().on_part(1)),
            (Action::SessionStop {}, position()),
            (Action::SessionList {}, deployment()),
            (Action::SessionScreen {}, position()),
            (Action::SessionKey { key: "enter".into() }, position()),
            (Action::SessionInput { text: "y".into() }, position()),
            (report, mission().at_position("builder")),
            (handoff, mission()),
            (Action::LogRead { filter: LogFilter::default() }, deployment()),
            (Action::ToolShare { file: "tool.sh".into(), summary: "s".into() }, deployment()),
            (Action::ToolboxRead { tool: None }, deployment()),
            (Action::CalloutAdd { text: "heads up".into() }, deployment()),
            (Action::CalloutList {}, deployment()),
            (Action::ChannelOpen { port: 4620, key: None }, Subject::default()),
            (Action::ChannelClose {}, Subject::default()),
            (Action::ChannelSubscribe { address: "host:4620".into(), key: "k".into() }, Subject::default()),
            (Action::ChannelUnsubscribe { address: "host:4620".into() }, Subject::default()),
            (Action::ChannelStatus {}, Subject::default()),
            (Action::ChannelDeployments {}, deployment()),
            (Action::ChannelDescribe { text: "we build".into() }, deployment()),
            (Action::ChannelSend { to: "m/d".into(), text: "hi".into() }, deployment()),
            (Action::ChannelLog { limit: 10 }, Subject::default()),
            (Action::ChannelSwitch { send: Some(ChannelSwitch::Free), receive: None }, deployment()),
            (Action::HooksTrust {}, folder()),
            (Action::HooksStatus {}, folder()),
        ]
    }

    fn sample_entry() -> Entry {
        Entry { id: 1, deployment: "d_4f2".into(), at_ms: 0, mission: None, from: "admin".into(), to: None, kind: EntryKind::Note, text: "n".into(), answers: None }
    }

    fn sample_decision() -> Decision {
        let decided_by = Decider { position: "builder".into(), operator: "builder".into(), harness: Some("claude".into()), model: None };
        let options = vec![DecisionOption { condition: "work is committed".into(), next: "reviewer".into() }];
        let situation = HandoffSituation { pipeline: "feature".into(), mission_title: "Add a hello file".into(), round: 0, seconds_on_step: Some(180) };
        Decision { kind: DecisionKind::Handoff, decided_by, options, choice: "reviewer".into(), situation, text: "built".into() }
    }

    fn every_event() -> Vec<EventBody> {
        let session = SessionInfo { deployment: "d_4f2".into(), position: "builder".into(), mission: None, activity: Activity::Idle, can_see_state: true, detail: None, is_stuck_starting: false, model: None, context_percent: None, part: None };
        let channel_entry = ChannelLogEntry { id: 1, at_ms: 0, kind: crate::ChannelLogKind::Sent, machine: None, from: None, to: None, text: "t".into() };
        vec![
            EventBody::EntryAdded { entry: sample_entry() },
            EventBody::EntryDelivered { entry: sample_entry() },
            EventBody::SessionChanged { session },
            EventBody::ChannelsChanged { channels: Channels::default() },
            EventBody::ChannelLogged { entry: channel_entry },
            EventBody::SetupChanged {},
            EventBody::DecisionMade { decision: sample_decision() },
            EventBody::DecisionJudged { judgment: Judgment::new(JudgmentReason::SentBack, Ulid::nil()) },
        ]
    }

    fn documented_names() -> BTreeSet<String> {
        ACTIONS_DOC
            .lines()
            .filter_map(|line| line.strip_prefix(ROW_START)?.split('`').next().map(str::to_string))
            .collect()
    }

    #[test]
    fn docs_actions_lists_every_name_and_no_other() {
        let action_names: Vec<String> = every_action().into_iter().map(|(action, _)| action.name()).collect();
        let distinct_actions: BTreeSet<&String> = action_names.iter().collect();
        assert_eq!(distinct_actions.len(), action_names.len(), "an action is listed twice");
        let event_names = every_event().into_iter().map(|event| event.name());
        let every_name: BTreeSet<String> = action_names.into_iter().chain(event_names).collect();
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
    fn every_envelope_survives_a_json_round_trip() {
        let actions = every_action().into_iter().map(|(action, subject)| admin_action(action, subject));
        let events = every_event().into_iter().map(|event| Envelope::new(Actor::legion("m"), Subject::default(), Body::Event(event)));
        let result = Envelope::new(Actor::legion("m"), Subject::default(), Body::Result(ActionResult { name: "legion.ping".into(), reply_to: None, outcome: Outcome::Error("e".into()) }));
        actions.chain(events).chain(std::iter::once(result)).for_each(|envelope| {
            let json = serde_json::to_value(&envelope).unwrap();
            assert_eq!(round_trip_json(&envelope), json);
        });
    }

    #[test]
    fn ids_go_in_the_subject() {
        let part = Subject::in_deployment("d").on_mission("BNCD7Q").on_part(2);
        assert_eq!(part, Subject { deployment: Some("d".into()), mission: Some("BNCD7Q".into()), part: Some(2), ..Subject::default() });
        let post = Action::EntryPost { kind: EntryKind::Note, to: None, text: "n".into(), answers: None };
        assert_eq!(serde_json::to_value(&post).unwrap()["data"], serde_json::json!({ "kind": "note", "to": null, "text": "n", "answers": null }));
        assert_eq!(Subject::in_folder("/repo"), Subject { folder: Some("/repo".into()), ..Subject::default() });
    }

    #[test]
    fn only_a_session_actor_naming_both_is_a_caller() {
        let session = Actor::from_caller(Some(Caller { deployment: "d".into(), position: "p".into() }), Via::Mcp);
        assert_eq!(session.kind, ActorKind::Session);
        assert!(session.caller().is_some());
        assert_eq!(Actor::from_caller(None, Via::Cli).caller(), None);
        assert_eq!(Actor { position: None, ..session.clone() }.caller(), None);
        assert_eq!(Actor { kind: ActorKind::Admin, ..session }.caller(), None);
    }
}
