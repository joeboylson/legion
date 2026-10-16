//! Starting, stopping and looking into sessions.

use std::{
    path::PathBuf,
    sync::Arc,
};

use legion_proto::{role_of_position, Activity, Deployment, Entry, EntryKind, LogFilter, MissionId, NewEntry, Reply, Role, SessionInfo, COMMANDER, STRATEGIST};
use legion_store::{PartCheckout, Store};

use crate::{
    shared_tools::{shared_tools, shared_tools_folder},
    mission_parts::{part_first_prompt, part_instructions},
    constants::{STOPPED_ON_REQUEST_REASON, STRATEGIST_DISALLOWED_TOOLS, DEFAULT_OPERATOR_COPY_LIMIT, PROMPTS_FOLDER_NAME, MISSION_BRANCH_PREFIX, RECENT_POSTMORTEM_COUNT, WORKTREES_FOLDER_NAME},
    daemon::{Daemon, State},
    entry_filter::briefing_history,
    git::{create_worktree, current_branch, is_git_repo},
    naming::{choose_position, copy_positions, idle_copy_to_free, mission_checkout_name, operator_of_position},
    permission_answers::answers_permission_question,
    callouts::{callouts_path, read_callouts},
    harness::read_harness,
    model_choice::{model_choice, CLAUDE_CODE_HARNESS},
    prompts::{commander_prompt, operator_prompt, strategist_prompt, MissionBriefing, OperatorBriefing, StrategistBriefing, ToolNaming},
    session_arguments::{legion_tools_config, LaunchPlan},
    session_programs::{session_program, write_session_file, LaunchPlace},
    team_changes::{read_team, team_fingerprint, Team},
    sessions::{spawn_session, Session, SpawnRequest},
    permission_rules::opencode_permissions,
    setup::{clear_at_percent, definition_path, read_operator, read_pipeline, read_settings, strategist_check_minutes, OPERATORS_FOLDER_NAME, OPERATOR_CONFIG_FILE_NAME},
    terminal_key::TerminalKey,
};

/// What to start, and on what.
pub struct StartRequest<'a> {
    pub operator: &'a str,
    pub mission: Option<&'a MissionId>,
    /// One part of a split mission: the session works in that part's
    /// checkout and is told to do only that part.
    pub part: Option<u32>,
    /// The position to take when it's free, such as builder-2: a session
    /// coming back after a restart keeps its name.
    pub position: Option<&'a str>,
    pub starter: &'a str,
    /// Replaces the usual first prompt, as when Legion restarts a session.
    pub first_prompt: Option<String>,
}

/// A template session's files sit next to its prompt file: the tools
/// config, and the template's own config file named after the harness.
const PROMPT_FILE_EXTENSION: &str = "md";
const TOOLS_CONFIG_FILE_EXTENSION: &str = "tools.json";
const CONFIG_FILE_EXTENSION: &str = "json";

const STRATEGIST_FIRST_PROMPT: &str = "Wait for Legion's first speed check.";
const COMMANDER_FIRST_PROMPT: &str = "Your deployment has started. Check its missions with the missions tool and start on any that are waiting.";

/// A waiting session costs nothing, so only starting, busy and asking ones
/// count, and a halted one, which holds its work until a person answers.
pub fn is_busy(activity: Activity) -> bool {
    matches!(activity, Activity::Starting | Activity::Busy | Activity::Permission | Activity::Halted)
}

/// A template session with no server never says it's idle, so it would hold
/// a place under the machine's limit for good.
pub fn counts_against_limit(activity: Activity, reports_itself: bool, has_server: bool) -> bool {
    (!reports_itself || has_server) && is_busy(activity)
}

pub fn busy_session_count<'a>(sessions: impl Iterator<Item = &'a Session>) -> usize {
    sessions.filter(|session| counts_against_limit(session.activity, session.reports_itself, session.server.is_some())).count()
}

fn started_text(position: &str, mission: Option<&MissionId>, part: Option<u32>, starter: &str) -> String {
    match (mission.map(MissionId::tail), part) {
        (Some(mission), Some(part)) => format!("{position} started on part {part} of mission {mission} (by {starter})"),
        (Some(mission), None) => format!("{position} started on mission {mission} (by {starter})"),
        (None, _) => format!("{position} started (by {starter})"),
    }
}

/// The checkout of the part a session starts on, if it starts on one.
fn part_checkout_for(store: &dyn Store, mission: Option<&MissionId>, part: Option<u32>) -> Result<Option<PartCheckout>, String> {
    let Some(number) = part else { return Ok(None) };
    let mission = mission.ok_or("a part needs its mission too")?;
    let checkout = store
        .parts(mission)?
        .into_iter()
        .find(|checkout| checkout.part.number == number)
        .ok_or_else(|| format!("mission {} has no part {number}", mission.tail()))?;
    if checkout.part.is_merged {
        return Err(format!("part {number} of mission {} is already merged", mission.tail()));
    }
    Ok(Some(checkout))
}

/// The note of the mission's latest handoff, when that handoff names `operator`
/// as next. The commander starts the next operator without sending the note,
/// so it rides in the first prompt rather than a message that may land before
/// the session listens.
fn handoff_note_for<'a>(operator: &str, history: &'a [Entry]) -> Option<&'a str> {
    history
        .iter()
        .rev()
        .find(|entry| entry.kind == EntryKind::Handoff)
        .and_then(|entry| entry.text.strip_prefix("→ "))
        .and_then(|text| text.split_once(": "))
        .filter(|(next, _)| next.split(',').any(|name| name.trim() == operator))
        .map(|(_, note)| note)
}

fn operator_first_prompt(mission: Option<&MissionId>, handoff_note: Option<&str>) -> String {
    match (mission.map(MissionId::tail), handoff_note) {
        (Some(mission), Some(note)) => format!("Start on mission {mission}. Your step, as it was handed to you:\n\n{note}"),
        (Some(mission), None) => format!("Start on mission {mission}."),
        (None, _) => "Wait for the commander to send you a mission.".into(),
    }
}

/// The commander's launch, and the team it's told about, to notice changes later.
fn commander_launch(state: &State, folder_index: usize, deployment: &Deployment, first_prompt: Option<String>) -> Result<(LaunchPlan, String), String> {
    let folder = &state.folders[folder_index];
    if state.running_positions(&deployment.id).iter().any(|position| position == COMMANDER) {
        return Err("the commander is already running".into());
    }
    let team = read_team(&folder.path, &deployment.pipeline);
    let fingerprint = team_fingerprint(&team);
    let Team { pipeline_text, copy_limits } = team?;
    let settings = read_settings(&folder.path)?;
    let recent_postmortems = folder.recent_entries_of_kind(EntryKind::Postmortem, RECENT_POSTMORTEM_COUNT)?;
    let launch = LaunchPlan {
        position: COMMANDER.to_string(),
        system_prompt: commander_prompt(deployment, &pipeline_text, &copy_limits, &recent_postmortems, &read_callouts(&folder.path), &ToolNaming::claude()),
        model_choice: model_choice(None, &settings.models),
        template: None,
        permission_mode: settings.permission_mode,
        allowed_tools: Vec::new(),
        disallowed_tools: Vec::new(),
        first_prompt: first_prompt.unwrap_or_else(|| COMMANDER_FIRST_PROMPT.into()),
        clear_at: clear_at_percent(None, settings.clear_at, false),
    };
    Ok((launch, fingerprint))
}

/// The strategist works in the folder itself, reading only; like the
/// commander, it doesn't count against the machine's limit when it starts.
fn strategist_launch(state: &State, folder_index: usize, deployment: &Deployment) -> Result<LaunchPlan, String> {
    let folder = &state.folders[folder_index];
    if state.running_positions(&deployment.id).iter().any(|position| position == STRATEGIST) {
        return Err("the strategist is already running".into());
    }
    let settings = read_settings(&folder.path)?;
    let every_minutes = strategist_check_minutes(&settings).ok_or("the strategist isn't enabled in legion.json")?;
    let team = read_team(&folder.path, &deployment.pipeline)?;
    let recent_postmortems = folder.recent_entries_of_kind(EntryKind::Postmortem, RECENT_POSTMORTEM_COUNT)?;
    let briefing = StrategistBriefing { team: &team, every_minutes, recent_postmortems: &recent_postmortems, callouts: &read_callouts(&folder.path), naming: &ToolNaming::claude() };
    Ok(LaunchPlan {
        position: STRATEGIST.to_string(),
        system_prompt: strategist_prompt(deployment, briefing),
        model_choice: model_choice(None, &settings.models),
        template: None,
        permission_mode: settings.permission_mode,
        allowed_tools: Vec::new(),
        disallowed_tools: STRATEGIST_DISALLOWED_TOOLS.iter().map(|tool| tool.to_string()).collect(),
        first_prompt: STRATEGIST_FIRST_PROMPT.into(),
        clear_at: clear_at_percent(None, settings.clear_at, false),
    })
}

fn operator_launch(
    state: &State,
    folder_index: usize,
    deployment: &Deployment,
    request: &StartRequest,
    first_prompt: Option<String>,
    max_busy_sessions: usize,
) -> Result<LaunchPlan, String> {
    let folder = &state.folders[folder_index];
    let operator_name = request.operator;
    let mission = request.mission;
    if busy_session_count(state.sessions.values()) >= max_busy_sessions {
        return Err(format!("the machine is at its limit of {max_busy_sessions} busy sessions; start {operator_name} once one is free"));
    }
    let (pipeline, pipeline_text) = read_pipeline(&folder.path, &deployment.pipeline)?;
    if !pipeline.operators.iter().any(|operator| operator == operator_name) {
        return Err(format!("{operator_name} isn't on the team {} ({})", legion_proto::pipeline_phrase(&deployment.pipeline), pipeline.operators.join(", ")));
    }
    let operator = read_operator(&folder.path, operator_name)?;
    let settings = read_settings(&folder.path)?;
    let choice = model_choice(operator.config.model.as_deref(), &settings.models);
    let template = (choice.harness != CLAUDE_CODE_HARNESS).then(|| read_harness(&folder.path, &choice.harness)).transpose()?;
    // A template session's rules are turned into OpenCode's when it starts; checking
    // them here lets the error name the operator's file.
    if template.is_some() {
        let permission_mode = operator.config.permission_mode.or(settings.permission_mode);
        opencode_permissions(&operator.config.allowed_tools, &operator.config.disallowed_tools, permission_mode)
            .map_err(|error| format!("{OPERATORS_FOLDER_NAME}/{operator_name}/{OPERATOR_CONFIG_FILE_NAME}: {error}"))?;
    }
    let naming = template.as_ref().map_or_else(ToolNaming::claude, ToolNaming::of_template);
    let copy_limit = operator.config.limit.unwrap_or(DEFAULT_OPERATOR_COPY_LIMIT);
    let position = choose_position(&copy_positions(operator_name, copy_limit), &state.running_positions(&deployment.id), request.position)
        .ok_or_else(|| format!("{operator_name} is at its limit of {copy_limit} running at once"))?;
    let mission_with_history = mission
        .map(|mission_id| {
            let (_, body) = state.mission_with_body(folder_index, &deployment.id, mission_id)?;
            let history = briefing_history(folder.store(&deployment.id)?.entries(&deployment.id, &LogFilter { mission: Some(mission_id.as_str().into()), ..Default::default() })?);
            Ok::<_, String>((mission_id, body, history))
        })
        .transpose()?;
    let briefing = mission_with_history.as_ref().map(|(mission_id, body, history)| MissionBriefing { mission: mission_id, body, history });
    let tools = shared_tools(&folder.path);
    let tools_folder = shared_tools_folder(&folder.path);
    let base_branch = current_branch(&folder.path);
    let callouts = read_callouts(&folder.path);
    let operator_briefing = OperatorBriefing {
        operator: &operator,
        pipeline: &pipeline,
        pipeline_text: &pipeline_text,
        shared_tools: &tools,
        shared_tools_folder: &tools_folder,
        base_branch: base_branch.as_deref(),
        callouts: &callouts,
        definition_file: &definition_path(&folder.path, operator_name),
        callouts_file: &callouts_path(&folder.path),
        naming: &naming,
        on_template: template.is_some(),
    };
    let system_prompt = operator_prompt(&position, deployment, operator_briefing, briefing);
    let clear_at = clear_at_percent(operator.config.clear_at, settings.clear_at, template.is_some());
    Ok(LaunchPlan {
        position,
        system_prompt,
        model_choice: choice,
        template,
        permission_mode: operator.config.permission_mode.or(settings.permission_mode),
        clear_at,
        allowed_tools: operator.config.allowed_tools,
        disallowed_tools: operator.config.disallowed_tools,
        first_prompt: first_prompt.unwrap_or_else(|| {
            let handoff_note = mission_with_history.as_ref().and_then(|(_, _, history)| handoff_note_for(operator_name, history));
            operator_first_prompt(mission, handoff_note)
        }),
    })
}

/// A mission works in its own worktree, made the first time anyone starts
/// on it. Without git, or once it's finished, sessions work in the folder.
fn mission_working_folder(state: &State, folder_index: usize, deployment_id: &str, mission: Option<&MissionId>) -> Result<PathBuf, String> {
    let folder = &state.folders[folder_index];
    let Some(mission_id) = mission else { return Ok(folder.path.clone()) };
    if !is_git_repo(&folder.path) {
        return Ok(folder.path.clone());
    }
    let store = folder.store(deployment_id)?;
    let worktree = match store.worktree(mission_id)? {
        Some(existing) => existing,
        None => {
            let title = store.mission(deployment_id, mission_id)?.title;
            let worktree_name = mission_checkout_name(mission_id, &title);
            let worktree_path = folder.outside_folder.join(WORKTREES_FOLDER_NAME).join(&worktree_name);
            let created = create_worktree(&folder.path, &worktree_path, &format!("{MISSION_BRANCH_PREFIX}{worktree_name}"))?;
            store.add_worktree(mission_id, &created)?;
            created
        }
    };
    Ok(if worktree.is_removed { folder.path.clone() } else { PathBuf::from(worktree.path) })
}

impl Daemon {
    /// `first_prompt` replaces the usual one, as when Legion restarts a session.
    /// When every copy of an operator is taken and one is idle, ends that one
    /// so the new work can start. Its handoff note is in the log.
    fn free_idle_copy(&self, deployment_key: &str, operator: &str, mission: Option<&MissionId>, part: Option<u32>) -> Result<(), String> {
        let freed = {
            let mut state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_open_deployment(deployment_key)?;
            let limit = read_operator(&state.folders[folder_index].path, operator)?.config.limit.unwrap_or(DEFAULT_OPERATOR_COPY_LIMIT);
            // A copy already on this mission (or part) keeps what it knows: it gets a message, not a restart.
            let already_on_it = state.sessions.values().find(|session| {
                session.deployment == deployment.id
                    && operator_of_position(&session.position) == operator
                    && mission.is_some()
                    && session.mission.as_ref() == mission
                    && session.part == part
            });
            if let Some(session) = already_on_it {
                return Err(format!(
                    "{} is already on mission {} ({}): send it the work with the send tool instead of starting it",
                    session.position,
                    session.mission.as_ref().map(MissionId::tail).unwrap_or_default(),
                    session.activity.label()
                ));
            }
            let running: Vec<(String, bool)> = state
                .sessions
                .values()
                .filter(|session| session.deployment == deployment.id)
                .map(|session| (session.position.clone(), session.activity == Activity::Idle))
                .collect();
            let Some(position) = idle_copy_to_free(&copy_positions(operator, limit), &running) else { return Ok(()) };
            let session_id = state.sessions.iter().find(|(_, session)| session.deployment == deployment.id && session.position == position).map(|(id, _)| id.clone());
            // Taken out now, so its position is free for the new session at once.
            let Some(mut session) = session_id.and_then(|id| state.sessions.remove(&id)) else { return Ok(()) };
            session.stop("idle, freed for another session")?;
            (deployment.id, session.info())
        };
        let (deployment_id, info) = freed;
        self.announce_session(&SessionInfo { activity: Activity::Ended, ..info.clone() });
        let held = info.mission.as_ref().map(|held_mission| format!(" on mission {}", held_mission.tail())).unwrap_or_default();
        let wanted = mission.map(|wanted_mission| format!(" on mission {}", wanted_mission.tail())).unwrap_or_default();
        let text = format!("{} was idle{held}, so Legion ended it to start {operator}{wanted}", info.position);
        self.post_entry(&deployment_id, legion_proto::LEGION, NewEntry { kind: EntryKind::SessionEnded, mission: info.mission.map(String::from), to: Some(info.position.clone()), text, answers: None })?;
        Ok(())
    }

    /// `first_prompt` replaces the usual one, as when Legion restarts a session.
    pub fn start_session(
        self: &Arc<Self>,
        deployment_key: &str,
        operator: &str,
        mission: Option<&MissionId>,
        starter: &str,
        first_prompt: Option<String>,
    ) -> Result<Reply, String> {
        self.start_session_on(deployment_key, StartRequest { operator, mission, part: None, position: None, starter, first_prompt })
    }

    pub fn start_session_on(self: &Arc<Self>, deployment_key: &str, request: StartRequest) -> Result<Reply, String> {
        let StartRequest { operator, mission, part, starter, .. } = request;
        let max_busy_sessions = self.machine_settings()?.max_busy_sessions;
        let role = role_of_position(operator);
        if role == Role::Operator {
            self.free_idle_copy(deployment_key, operator, mission, part)?;
        }
        let (spawn_request, commanders_team) = {
            let state = self.state.lock().unwrap();
            let (folder_index, deployment) = state.find_open_deployment(deployment_key)?;
            let part_checkout = part_checkout_for(state.folders[folder_index].store(&deployment.id)?, mission, part)?;
            let first_prompt = match (&part_checkout, mission) {
                (Some(checkout), Some(mission_id)) => Some(request.first_prompt.clone().unwrap_or_else(|| part_first_prompt(mission_id, checkout.part.number))),
                _ => request.first_prompt.clone(),
            };
            let (mut launch, commanders_team) = match role {
                Role::Commander => {
                    let (launch, fingerprint) = commander_launch(&state, folder_index, &deployment, first_prompt)?;
                    (launch, Some(fingerprint))
                }
                Role::Strategist => (strategist_launch(&state, folder_index, &deployment)?, None),
                Role::Operator => (operator_launch(&state, folder_index, &deployment, &request, first_prompt, max_busy_sessions)?, None),
            };
            if let Some(checkout) = &part_checkout {
                launch.system_prompt = format!("{}\n\n{}", launch.system_prompt, part_instructions(&checkout.part));
            }
            let tools_config = legion_tools_config(&self.config.binary_folder, &self.config.socket_path, &deployment.id, &launch.position);
            let prompt_file = self.config.data_folder.join(PROMPTS_FOLDER_NAME).join(format!("{}-{}.{PROMPT_FILE_EXTENSION}", deployment.id, launch.position));
            write_session_file(&prompt_file, &launch.system_prompt)?;
            let working_folder = match &part_checkout {
                Some(checkout) => PathBuf::from(&checkout.path),
                None => mission_working_folder(&state, folder_index, &deployment.id, mission)?,
            };
            let tools_config_file = prompt_file.with_extension(TOOLS_CONFIG_FILE_EXTENSION);
            let config_file = prompt_file.with_extension(format!("{}.{CONFIG_FILE_EXTENSION}", launch.model_choice.harness));
            let place = LaunchPlace {
                deployment_id: &deployment.id,
                tools_config: &tools_config,
                prompt_file: &prompt_file,
                tools_config_file: &tools_config_file,
                config_file: &config_file,
                working_folder: &working_folder,
                binary_folder: &self.config.binary_folder,
                socket_path: &self.config.socket_path,
            };
            let program = session_program(&launch, &place)?;
            // Claude's model is shown once its add-on says which it runs.
            let model = program.reports_itself().then(|| launch.model_choice.name.clone()).flatten();
            let spawn_request = SpawnRequest {
                deployment: deployment.id,
                position: launch.position,
                mission: mission.cloned(),
                part,
                working_folder,
                program,
                model,
                clear_at: launch.clear_at,
                permission_mode: launch.permission_mode,
            };
            (spawn_request, commanders_team)
        };
        let deployment_id = spawn_request.deployment.clone();
        let position = spawn_request.position.clone();
        let info = spawn_session(self, spawn_request)?;
        if let Some(fingerprint) = commanders_team {
            self.record_team_told_to_commander(&deployment_id, fingerprint);
        }
        let started = NewEntry { kind: EntryKind::SessionStarted, mission: mission.map(|started_on| started_on.as_str().into()), to: None, text: started_text(&position, mission, part, starter), answers: None };
        self.post_entry(&deployment_id, &position, started)?;
        Ok(Reply::Session { session: info })
    }

    pub fn stop_session(&self, deployment_key: &str, position: &str) -> Result<Reply, String> {
        let mut state = self.state.lock().unwrap();
        let (_, deployment) = state.find_deployment(deployment_key)?;
        let session = state.session_in_deployment(&deployment.id, position)?;
        session.stop(STOPPED_ON_REQUEST_REASON)?;
        Ok(Reply::Done)
    }

    pub fn list_sessions(&self, deployment_key: Option<&str>) -> Result<Reply, String> {
        let state = self.state.lock().unwrap();
        let deployment_id = deployment_key.map(|key| state.find_deployment(key).map(|(_, deployment)| deployment.id)).transpose()?;
        let mut sessions: Vec<SessionInfo> = state
            .sessions
            .values()
            .filter(|session| deployment_id.as_ref().is_none_or(|id| &session.deployment == id))
            .map(Session::info)
            .collect();
        sessions.sort_by(|first, second| (&first.deployment, &first.position).cmp(&(&second.deployment, &second.position)));
        Ok(Reply::Sessions { sessions })
    }

    pub fn read_screen(&self, deployment_key: &str, position: &str) -> Result<Reply, String> {
        let mut state = self.state.lock().unwrap();
        let (_, deployment) = state.find_deployment(deployment_key)?;
        let session = state.session_in_deployment(&deployment.id, position)?;
        Ok(Reply::Screen { text: session.screen_text(), ansi: session.screen_ansi(), history: session.screen_history() })
    }

    pub fn type_input(&self, deployment_key: &str, position: &str, text: &str) -> Result<Reply, String> {
        self.send_to_terminal(deployment_key, position, text.as_bytes())
    }

    pub fn press_key(&self, deployment_key: &str, position: &str, key_name: &str) -> Result<Reply, String> {
        self.send_to_terminal(deployment_key, position, TerminalKey::from_name(key_name)?.bytes())
    }

    /// Sends what a person typed or pressed. An answer to a waiting
    /// permission question marks the session busy at once: Claude says only
    /// when the tool call ends, which for a slow tool is long after.
    fn send_to_terminal(&self, deployment_key: &str, position: &str, bytes: &[u8]) -> Result<Reply, String> {
        let answered = {
            let mut state = self.state.lock().unwrap();
            let (_, deployment) = state.find_deployment(deployment_key)?;
            let session = state.session_in_deployment(&deployment.id, position)?;
            session.type_bytes(bytes)?;
            let is_answer = session.activity == Activity::Permission && answers_permission_question(bytes);
            if is_answer {
                session.activity = Activity::Busy;
                session.detail = None;
                session.permission_asked_at = None;
            }
            is_answer.then(|| session.info())
        };
        if let Some(info) = answered {
            self.announce_session(&info);
        }
        Ok(Reply::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::test_mission_id;

    #[test]
    fn only_working_sessions_are_busy() {
        assert!(is_busy(Activity::Busy) && is_busy(Activity::Permission) && is_busy(Activity::Starting) && is_busy(Activity::Halted));
        assert!(!is_busy(Activity::Idle) && !is_busy(Activity::Ended));
    }

    #[test]
    fn a_template_session_without_a_server_never_counts_against_the_limit() {
        assert!(counts_against_limit(Activity::Starting, false, false));
        assert!(!counts_against_limit(Activity::Starting, true, false));
        assert!(!counts_against_limit(Activity::Busy, true, false));
        assert!(!counts_against_limit(Activity::Idle, false, false));
    }

    #[test]
    fn a_busy_session_with_a_server_counts_and_an_idle_or_unreachable_one_does_not() {
        assert!(counts_against_limit(Activity::Busy, true, true));
        assert!(!counts_against_limit(Activity::Idle, true, true));
        assert!(!counts_against_limit(Activity::Unreachable, true, true));
    }

    #[test]
    fn the_start_entry_names_the_mission_and_starter() {
        let mission = test_mission_id(3);
        assert_eq!(started_text("builder", Some(&mission), None, "commander"), "builder started on mission 000003 (by commander)");
        assert_eq!(started_text("builder-2", Some(&mission), Some(2), "commander"), "builder-2 started on part 2 of mission 000003 (by commander)");
        assert_eq!(started_text("commander", None, None, "human"), "commander started (by human)");
    }

    #[test]
    fn an_operator_without_a_mission_waits() {
        assert_eq!(operator_first_prompt(Some(&test_mission_id(2)), None), "Start on mission 000002.");
        assert!(operator_first_prompt(None, None).starts_with("Wait"));
    }

    fn handoff(id: i64, text: &str) -> Entry {
        Entry { id, deployment: "d".into(), at_ms: id, mission: Some(test_mission_id(2)), from: "manager".into(), to: Some(COMMANDER.into()), kind: EntryKind::Handoff, text: text.into(), answers: None }
    }

    #[test]
    fn the_first_prompt_carries_the_handoff_that_names_the_operator() {
        let history = [handoff(1, "→ builder: old task"), handoff(2, "→ builder: TASK 3: edit a.rb")];
        let note = handoff_note_for("builder", &history);
        assert_eq!(note, Some("TASK 3: edit a.rb"));
        assert_eq!(operator_first_prompt(Some(&test_mission_id(2)), note), "Start on mission 000002. Your step, as it was handed to you:\n\nTASK 3: edit a.rb");
    }

    #[test]
    fn a_handoff_to_a_list_names_each_operator_in_it() {
        assert_eq!(handoff_note_for("reviewer", &[handoff(1, "→ checker, reviewer: built")]), Some("built"));
    }

    #[test]
    fn a_latest_handoff_to_someone_else_carries_nothing() {
        let history = [handoff(1, "→ builder: task"), handoff(2, "→ manager: built")];
        assert_eq!(handoff_note_for("builder", &history), None);
        assert_eq!(handoff_note_for("builder-2", &[handoff(1, "→ builder: task")]), None);
    }
}
