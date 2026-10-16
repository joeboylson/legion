//! What a session may ask legiond to do. The admin (a caller that isn't a
//! session) may do everything; sessions only act in their own deployment.

use legion_proto::{Action, EntryKind, Role, Subject, Via, COMMANDER};

const STRATEGIST_REFUSAL: &str = "the strategist only suggests: it reads the deployment and sends the commander suggestions with suggest_speedup";

/// The strategist reads, looks at screens, messages the commander, and
/// writes postmortems and callouts: nothing else.
fn strategist_action_targets<'a>(action: &Action, subject: &'a Subject) -> Result<Option<&'a str>, String> {
    match action {
        Action::LegionPing {} => Ok(None),
        Action::MissionList {} | Action::MissionRead {} | Action::LogRead { .. } | Action::SessionScreen {} | Action::SessionList {} => named_deployment(subject),
        Action::EntryPost { kind: EntryKind::Message, to, .. } if to.as_deref() == Some(COMMANDER) => named_deployment(subject),
        Action::EntryPost { kind: EntryKind::Postmortem, .. } => named_deployment(subject),
        Action::CalloutAdd { .. } | Action::CalloutList {} | Action::ToolboxRead { .. } => named_deployment(subject),
        _ => Err(STRATEGIST_REFUSAL.into()),
    }
}

/// A session acts in the deployment its action names, and must name one.
fn named_deployment(subject: &Subject) -> Result<Option<&str>, String> {
    subject.deployment.as_deref().map(Some).ok_or_else(|| "say which deployment".to_string())
}

const OPERATOR_ENTRY_KINDS: &[EntryKind] = &[
    EntryKind::Note,
    EntryKind::Message,
    EntryKind::Question,
    EntryKind::Handoff,
    EntryKind::Done,
    EntryKind::Blocked,
    EntryKind::Suggestion,
    EntryKind::Decision,
];

/// The commander also passes the admin's answers back.
const COMMANDER_ONLY_ENTRY_KINDS: &[EntryKind] =
    &[EntryKind::Paused, EntryKind::Resumed, EntryKind::Postmortem, EntryKind::Answer];

/// Whether a session adds this kind of entry through its tools.
pub fn is_session_entry_kind(kind: EntryKind) -> bool {
    OPERATOR_ENTRY_KINDS.contains(&kind) || COMMANDER_ONLY_ENTRY_KINDS.contains(&kind)
}

fn can_add_entry(role: Role, kind: EntryKind) -> bool {
    let is_operator_kind = OPERATOR_ENTRY_KINDS.contains(&kind);
    let is_commander_kind = role == Role::Commander && COMMANDER_ONLY_ENTRY_KINDS.contains(&kind);
    is_operator_kind || is_commander_kind
}

#[derive(Clone, Copy)]
enum AllowedTo {
    CommanderAndHuman,
    HumanOnly,
}

fn refusal(allowed_to: AllowedTo, what: &str) -> String {
    let who_can = match allowed_to {
        AllowedTo::CommanderAndHuman => "the commander or the admin",
        AllowedTo::HumanOnly => "the admin",
    };
    format!("a session can't {what}; that's for {who_can}")
}

/// Who else may add a kind of entry a session was refused.
fn allowed_to_add(kind: EntryKind) -> AllowedTo {
    if COMMANDER_ONLY_ENTRY_KINDS.contains(&kind) {
        AllowedTo::CommanderAndHuman
    } else {
        AllowedTo::HumanOnly
    }
}

/// How Legion relays what a session's harness says about itself: the
/// add-on's reports, and an OpenCode server's state and step lines.
pub fn is_harness_via(via: Option<&Via>) -> bool {
    matches!(via, Some(Via::Addon | Via::Opencode))
}

/// From a session's harness, Legion relays only its reports and, from an
/// OpenCode server, the lines it writes as each step ends.
fn harness_action_targets<'a>(via: Option<&Via>, action: &Action, subject: &'a Subject) -> Result<Option<&'a str>, String> {
    match action {
        Action::SessionReport { .. } => named_deployment(subject),
        Action::EntryPost { kind: EntryKind::Activity, .. } if via == Some(&Via::Opencode) => named_deployment(subject),
        other => Err(format!("a session's harness only reports what it's doing, not {}", other.name())),
    }
}

/// The deployment a session's action acts in (None when it acts in none), or
/// why its role can't take it.
pub fn session_action_targets<'a>(role: Role, via: Option<&Via>, action: &Action, subject: &'a Subject) -> Result<Option<&'a str>, String> {
    if is_harness_via(via) {
        return harness_action_targets(via, action, subject);
    }
    if role == Role::Strategist {
        return strategist_action_targets(action, subject);
    }
    let is_commander = role == Role::Commander;
    match action {
        Action::LegionPing {} => Ok(None),
        Action::MissionList {} | Action::MissionRead {} | Action::LogRead { .. } | Action::SessionList {} => named_deployment(subject),
        Action::EntryPost { kind, .. } if can_add_entry(role, *kind) => named_deployment(subject),
        Action::ToolShare { .. } | Action::PartFinish { .. } | Action::CalloutAdd { .. } | Action::CalloutList {} | Action::ToolboxRead { .. } => named_deployment(subject),
        Action::EntryPost { kind, .. } => Err(refusal(allowed_to_add(*kind), &format!("add {} entries", kind.as_str()))),
        Action::SessionStart { .. } | Action::SessionStop {} | Action::SessionScreen {} | Action::MissionFinish {} | Action::MissionDone { .. } | Action::MissionSplit { .. } if is_commander => {
            named_deployment(subject)
        }
        Action::SessionStart { .. } | Action::SessionStop {} | Action::SessionScreen {} | Action::MissionFinish {} | Action::MissionDone { .. } | Action::MissionSplit { .. } => {
            Err(refusal(AllowedTo::CommanderAndHuman, "start, stop or watch sessions, or finish or split missions"))
        }
        Action::MissionAdd { .. } => Err("only the admin creates missions; suggest one with the suggest tool".into()),
        Action::SessionKey { .. } | Action::SessionInput { .. } => Err(refusal(AllowedTo::HumanOnly, "type into a session")),
        Action::SessionReport { .. } => Err("a session reports what it's doing through its add-on or its server, not its tools".into()),
        Action::FolderAdd {}
        | Action::FolderList {}
        | Action::FolderRemove {}
        | Action::FolderRead {}
        | Action::OperatorAdd { .. }
        | Action::OperatorRemove { .. }
        | Action::PipelineAdd { .. }
        | Action::SettingsSet { .. }
        | Action::OperatorSet { .. }
        | Action::PipelineRemove { .. }
        | Action::OperatorDefine { .. }
        | Action::PipelineEdit { .. }
        | Action::DeploymentStart { .. }
        | Action::DeploymentList {}
        | Action::DeploymentClose {}
        | Action::DeploymentRename { .. }
        | Action::DeploymentRepipe { .. }
        | Action::DeploymentReopen {}
        | Action::DeploymentDelete {} => Err(refusal(AllowedTo::HumanOnly, "change folders, operators or pipelines, or start, list or close deployments")),
        Action::HooksTrust {} | Action::HooksStatus {} => Err(refusal(AllowedTo::HumanOnly, "trust or look at hooks")),
        Action::EventsWatch {} => Err(refusal(AllowedTo::HumanOnly, "watch everything")),
        Action::ChannelDeployments {} | Action::ChannelDescribe { .. } | Action::ChannelSend { .. } if is_commander => named_deployment(subject),
        Action::ChannelDeployments {} | Action::ChannelDescribe { .. } | Action::ChannelSend { .. } => {
            Err(refusal(AllowedTo::CommanderAndHuman, "message other teams over channels"))
        }
        Action::ChannelOpen { .. }
        | Action::ChannelClose {}
        | Action::ChannelSubscribe { .. }
        | Action::ChannelUnsubscribe { .. }
        | Action::ChannelStatus {}
        | Action::ChannelLog { .. }
        | Action::ChannelSwitch { .. } => Err(refusal(AllowedTo::HumanOnly, "open, close or subscribe to channels, or set their permissions")),
    }
}

#[cfg(test)]
mod tests {
    use legion_proto::{command_actions::action_from_command, role_of_position, Command, LogFilter, NewEntry};

    use super::*;

    /// The deployment a session sending `command` would act in.
    fn targets(role: Role, command: &Command) -> Result<Option<String>, String> {
        let (action, subject) = action_from_command(command.clone());
        session_action_targets(role, Some(&Via::Mcp), &action, &subject).map(|target| target.map(str::to_string))
    }

    fn post(kind: EntryKind) -> Command {
        Command::Post { deployment: "r".into(), entry: NewEntry { kind, mission: None, to: None, text: String::new(), answers: None } }
    }

    fn start() -> Command {
        Command::SessionStart { deployment: "r".into(), operator: "builder".into(), mission: None, part: None }
    }

    #[test]
    fn roles_come_from_the_position() {
        assert_eq!(role_of_position("commander"), Role::Commander);
        assert_eq!(role_of_position("strategist"), Role::Strategist);
        assert_eq!(role_of_position("builder-2"), Role::Operator);
    }

    fn message_to(to: &str) -> Command {
        Command::Post { deployment: "r".into(), entry: NewEntry { kind: EntryKind::Message, mission: None, to: Some(to.into()), text: String::new(), answers: None } }
    }

    #[test]
    fn the_strategist_reads_watches_and_messages_only_the_commander() {
        let screen = Command::Screen { deployment: "r".into(), position: "builder".into() };
        assert_eq!(targets(Role::Strategist, &screen), Ok(Some("r".to_string())));
        assert_eq!(targets(Role::Strategist, &message_to("commander")), Ok(Some("r".to_string())));
        assert!(targets(Role::Strategist, &message_to("builder")).is_err());
    }

    #[test]
    fn the_strategist_never_commands() {
        let stop = Command::SessionStop { deployment: "r".into(), position: "builder".into() };
        let finish = Command::MissionFinish { deployment: "r".into(), mission: "BNCD7Q".into() };
        for command in [start(), stop, finish, post(EntryKind::Note), post(EntryKind::Handoff)] {
            assert!(targets(Role::Strategist, &command).unwrap_err().contains("only suggests"));
        }
    }

    #[test]
    fn only_the_commander_marks_a_mission_done() {
        let mark_done = Command::MissionMarkDone { deployment: "r".into(), mission: "BNCD7Q".into(), why: "w".into() };
        assert_eq!(targets(Role::Commander, &mark_done), Ok(Some("r".to_string())));
        assert!(targets(Role::Operator, &mark_done).is_err());
        assert!(targets(Role::Strategist, &mark_done).unwrap_err().contains("only suggests"));
    }

    #[test]
    fn ping_targets_no_deployment() {
        assert_eq!(targets(Role::Operator, &Command::Ping), Ok(None));
    }

    #[test]
    fn operators_read_and_report_in_their_deployment() {
        let read = Command::Log { deployment: "r".into(), filter: LogFilter::default() };
        assert_eq!(targets(Role::Operator, &read), Ok(Some("r".to_string())));
        for kind in OPERATOR_ENTRY_KINDS {
            assert_eq!(targets(Role::Operator, &post(*kind)), Ok(Some("r".to_string())), "{kind:?}");
        }
    }

    #[test]
    fn operators_cant_add_commander_entries() {
        for kind in COMMANDER_ONLY_ENTRY_KINDS {
            assert!(targets(Role::Operator, &post(*kind)).is_err(), "{kind:?}");
        }
    }

    #[test]
    fn commander_adds_its_own_entries() {
        for kind in COMMANDER_ONLY_ENTRY_KINDS {
            assert_eq!(targets(Role::Commander, &post(*kind)), Ok(Some("r".to_string())), "{kind:?}");
        }
    }

    #[test]
    fn nobody_in_a_session_writes_legions_own_entries() {
        for role in [Role::Commander, Role::Operator] {
            assert!(targets(role, &post(EntryKind::SessionStarted)).is_err());
            assert!(targets(role, &post(EntryKind::Finished)).is_err());
        }
    }

    #[test]
    fn only_the_commander_starts_sessions() {
        assert_eq!(targets(Role::Commander, &start()), Ok(Some("r".to_string())));
        assert!(targets(Role::Operator, &start()).is_err());
    }

    #[test]
    fn no_session_creates_missions_or_deployments() {
        let mission = Command::MissionAdd { deployment: "r".into(), title: "t".into(), body: "b".into() };
        let deployment = Command::DeploymentStart { folder: "f".into(), pipeline: "p".into(), name: None };
        for role in [Role::Commander, Role::Operator] {
            assert!(targets(role, &mission).is_err());
            assert!(targets(role, &deployment).is_err());
        }
    }

    #[test]
    fn refusals_name_who_can() {
        let close = Command::DeploymentClose { deployment: "r".into() };
        assert!(targets(Role::Operator, &close).unwrap_err().ends_with("that's for the admin"));
        let postmortem = targets(Role::Operator, &post(EntryKind::Postmortem)).unwrap_err();
        assert!(postmortem.ends_with("the commander or the admin"));
        let legion_entry = targets(Role::Commander, &post(EntryKind::Finished)).unwrap_err();
        assert!(legion_entry.ends_with("that's for the admin"));
    }

    #[test]
    fn no_session_types_into_another() {
        let input = Command::Input { deployment: "r".into(), position: "builder".into(), text: "y".into() };
        assert!(targets(Role::Commander, &input).is_err());
    }

    #[test]
    fn hooks_and_reports_are_not_a_sessions_to_send() {
        let subject = Subject { deployment: Some("r".into()), ..Subject::default() };
        for role in [Role::Commander, Role::Operator, Role::Strategist] {
            assert!(session_action_targets(role, Some(&Via::Mcp), &Action::HooksTrust {}, &subject).is_err());
            assert!(session_action_targets(role, Some(&Via::Mcp), &Action::HooksStatus {}, &subject).is_err());
        }
    }

    #[test]
    fn an_action_with_no_deployment_in_its_subject_is_refused() {
        let unnamed = Subject::default();
        assert!(session_action_targets(Role::Operator, Some(&Via::Mcp), &Action::MissionList {}, &unnamed).unwrap_err().contains("say which deployment"));
        assert!(session_action_targets(Role::Strategist, Some(&Via::Mcp), &Action::CalloutList {}, &unnamed).unwrap_err().contains("say which deployment"));
    }

    fn report() -> Action {
        Action::SessionReport { activity: legion_proto::Activity::Idle, detail: None, addon_version: None, model: None, context_percent: None, final_answer: None }
    }

    #[test]
    fn a_harness_only_reports_and_writes_step_lines() {
        let subject = Subject { deployment: Some("r".into()), ..Subject::default() };
        let step = Action::EntryPost { kind: EntryKind::Activity, to: None, text: "ran tests".into(), answers: None };
        for role in [Role::Commander, Role::Operator, Role::Strategist] {
            assert_eq!(session_action_targets(role, Some(&Via::Addon), &report(), &subject), Ok(Some("r")));
            assert_eq!(session_action_targets(role, Some(&Via::Opencode), &step, &subject), Ok(Some("r")));
            assert!(session_action_targets(role, Some(&Via::Addon), &step, &subject).is_err());
            assert!(session_action_targets(role, Some(&Via::Opencode), &Action::MissionFinish {}, &subject).is_err());
            assert!(session_action_targets(role, Some(&Via::Mcp), &report(), &subject).is_err());
        }
    }

    #[test]
    fn session_list_needs_a_deployment() {
        assert!(targets(Role::Operator, &Command::SessionList { deployment: None }).is_err());
    }
}
