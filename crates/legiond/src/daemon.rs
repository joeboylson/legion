//! legiond's shared state, and what everything else goes through: adding
//! deployment log entries and telling watchers. Actions come in through the door.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc, Mutex},
    time::Instant,
};

use legion_proto::{Activity, Entry, Envelope, EventBody, MissionId, NewEntry, SessionInfo, Subject, HUMAN, LEGION};
use legion_store::{now_ms, RESTARTED_FRESH_REASON};

use crate::context_handover::{note_request, on_turn_end, HandoverAction};
use crate::{
    action_record::RecordQueue,
    added_events::AddedEvents,
    channels::ChannelManager,
    door::Cause,
    session_reports::take_report_details,
    activity_entries::entry_for_activity_change,
    unreported_turns::{is_announcements_only, next_turn_is_announcements_only, unreported_turn_message},
    entry_routing::delivery_text,
    events::{machine_name, Events},
    folder_state::{read_folder_registry, FolderState},
    machine_settings::{read_machine_settings, MachineSettings},
    request_replays::RequestReplays,
    sessions::Session,
    store_adapters::{open_machine_store, DeploymentStore, StoreAdapter},
};

pub struct Config {
    pub data_folder: PathBuf,
    pub socket_path: PathBuf,
    pub addon_folder: PathBuf,
    pub claude_command: String,
    /// Where legiond and the legion command live.
    pub binary_folder: PathBuf,
    pub store_adapter: StoreAdapter,
}

pub struct Daemon {
    pub config: Config,
    pub state: Mutex<State>,
    pub events: Events,
    /// Which event each recent entry came out as, for its delivery's cause.
    pub added_events: AddedEvents,
    /// Each action's result by who asked and its ID, to answer a repeat.
    pub request_replays: RequestReplays<Envelope>,
    /// The channel this machine hosts and the ones it subscribes to.
    pub channels: ChannelManager,
    /// Set once legiond is stopping: sessions cut off by its exit are
    /// still remembered as running, so they come back when it starts again.
    pub is_shutting_down: AtomicBool,
}

/// Entries addressed to a session's position that none has had yet, oldest
/// first. None when legiond doesn't know the session.
pub fn pending_entries(state: &State, session_id: &str) -> Result<Option<Vec<Entry>>, String> {
    let Some(session) = state.sessions.get(session_id) else { return Ok(None) };
    state.deployment_store(&session.deployment)?.undelivered_entries(&session.deployment, &session.position, session.mission.as_ref()).map(Some)
}

/// Records that these entries reached the session, and whether its next
/// turn will only answer heads-ups.
pub fn mark_handed(state: &mut State, deployment: &str, session_id: &str, entries: &[Entry]) -> Result<(), String> {
    let entry_ids: Vec<i64> = entries.iter().map(|entry| entry.id).collect();
    state.deployment_store(deployment)?.mark_delivered(&entry_ids)?;
    let handed_kinds: Vec<legion_proto::EntryKind> = entries.iter().map(|entry| entry.kind).collect();
    if let (Some(only_announcements), Some(session)) = (is_announcements_only(&handed_kinds), state.sessions.get_mut(session_id)) {
        session.next_turn_answers_announcements = Some(next_turn_is_announcements_only(session.next_turn_answers_announcements, only_announcements));
    }
    Ok(())
}

pub struct State {
    pub folders: Vec<FolderState>,
    /// By session ID.
    pub sessions: HashMap<String, Session>,
    /// When Legion last restarted each deployment's commander after it ended by itself.
    pub commander_restarted_at: HashMap<String, i64>,
    /// Stalled work already pointed out to a commander, by deployment and stall.
    pub stalls_pointed_out: std::collections::HashSet<String>,
    /// Each deployment's pipeline and copy limits, as its commander last heard them.
    pub team_told_to_commander: HashMap<String, String>,
    /// Sessions to bring back after a restart once the machine has room.
    pub pending_restores: Vec<PendingRestore>,
    /// When each deployment's strategist last started, and was last asked for a check.
    pub strategist_started_at: HashMap<String, i64>,
    pub strategist_checked_at: HashMap<String, i64>,
    /// The action record of what's about no deployment.
    pub machine_record: DeploymentStore,
    /// When every store's record was last kept to its limits.
    pub record_kept_ms: Option<i64>,
}

/// A session that was running when legiond stopped, waiting for room to start again.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingRestore {
    pub deployment: String,
    pub position: String,
    pub mission: MissionId,
    pub part: Option<u32>,
}

/// What the add-on reports about its session.
pub struct ActivityReport {
    pub activity: Activity,
    pub detail: Option<String>,
    pub addon_version: Option<String>,
    pub model: Option<String>,
    pub context_percent: Option<u8>,
    /// What the session wrote at the end of a turn, with an idle report.
    pub final_answer: Option<String>,
}

impl Daemon {
    /// Starts writing the action record too.
    pub fn new(config: Config) -> Result<Arc<Daemon>, String> {
        let folders = read_folder_registry(&config.data_folder)
            .into_iter()
            .filter_map(|path| {
                FolderState::open(&config.data_folder, &path, &config.store_adapter)
                    .inspect_err(|error| eprintln!("{LEGION}d: skipping {}: {error}", path.display()))
                    .ok()
            })
            .collect();
        let machine = machine_name();
        let machine_record = open_machine_store(&config.store_adapter, &config.data_folder, &machine)?;
        let (record, queued_for_record) = RecordQueue::new();
        let events = Events::new(machine, record);
        let state = State {
            folders,
            sessions: HashMap::new(),
            commander_restarted_at: HashMap::new(),
            stalls_pointed_out: Default::default(),
            team_told_to_commander: HashMap::new(),
            pending_restores: Vec::new(),
            strategist_started_at: HashMap::new(),
            strategist_checked_at: HashMap::new(),
            machine_record,
            record_kept_ms: None,
        };
        let channels = ChannelManager::new(config.data_folder.clone(), events.clone());
        let daemon = Arc::new(Daemon { config, state: Mutex::new(state), events, channels, request_replays: RequestReplays::default(), added_events: AddedEvents::default(), is_shutting_down: AtomicBool::new(false) });
        daemon.start_action_record(queued_for_record)?;
        Ok(daemon)
    }

    /// Read fresh each time, so a change to settings.json needs no restart.
    pub fn machine_settings(&self) -> Result<MachineSettings, String> {
        read_machine_settings(&self.config.data_folder)
    }

    pub fn announce_session(&self, info: &SessionInfo) {
        let subject = Subject { deployment: Some(info.deployment.clone()), mission: info.mission.clone().map(String::from), part: info.part, position: Some(info.position.clone()), ..Subject::default() };
        self.events.send(EventBody::SessionChanged { session: info.clone() }, subject, None);
    }

    /// A session's report, taken through the door as the action `cause`:
    /// its new state, the entries that leads to, and a handover at a turn's end.
    pub fn apply_activity_report(self: &Arc<Self>, session_id: &str, report: ActivityReport, cause: Cause) {
        let change = {
            let mut state = self.state.lock().unwrap();
            let Some(session) = state.sessions.get_mut(session_id) else { return };
            if !take_report_details(session, &report) {
                return;
            }
            let logged = entry_for_activity_change(&session.position, session.activity, report.activity, report.detail.as_deref());
            let is_turn_starting = report.activity == Activity::Busy && session.activity != Activity::Busy;
            let finished_turn = match report.activity {
                Activity::Idle if session.is_answering_announcements => None,
                Activity::Idle => session.turn_started_ms.zip(report.final_answer.clone()),
                _ => None,
            };
            if report.activity == Activity::Idle {
                session.is_answering_announcements = false;
            }
            session.turn_started_ms = if is_turn_starting { Some(now_ms()) } else { session.turn_started_ms };
            if is_turn_starting {
                session.parked_entries.clear();
                session.is_answering_announcements = session.next_turn_answers_announcements.take().unwrap_or(false);
            }
            let is_new_permission_question = matches!(logged, Some((legion_proto::EntryKind::Permission, _)));
            session.permission_asked_at = match report.activity {
                Activity::Permission if is_new_permission_question => Some(Instant::now()),
                Activity::Permission => session.permission_asked_at,
                _ => None,
            };
            let is_turn_ending = report.activity == Activity::Idle && session.activity != Activity::Idle;
            let handover = if is_turn_ending {
                let has_work = session.mission.is_some() || session.position == legion_proto::COMMANDER;
                let (phase, action) = on_turn_end(session.handover, session.context_percent, session.clear_at, has_work);
                session.handover = phase;
                action
            } else {
                None
            };
            session.activity = report.activity;
            session.detail = report.detail;
            (session.info(), logged, finished_turn, handover)
        };
        let (info, logged, finished_turn, handover) = change;
        self.announce_session(&info);
        if let Some((kind, text)) = logged {
            let entry = NewEntry { kind, mission: info.mission.clone().map(String::from), to: Some(HUMAN.into()), text, answers: None };
            if let Err(error) = self.write_entry(cause, &info.deployment, &info.position, entry) {
                eprintln!("{LEGION}d: {error}");
            }
        }
        match handover {
            Some(HandoverAction::AskForNote { percent, clear_at }) => self.ask_for_handover_note(&info, percent, clear_at, cause),
            Some(HandoverAction::Restart) => self.end_for_fresh_start(session_id),
            // The turn that wrote the note is the handover itself, not news.
            None => {
                if let Some((turn_started_ms, answer)) = finished_turn {
                    self.forward_unreported_turn(&info, turn_started_ms, &answer, cause);
                }
            }
        }
    }

    fn ask_for_handover_note(self: &Arc<Self>, info: &SessionInfo, percent: u8, clear_at: u8, cause: Cause) {
        let text = note_request(&info.position, info.mission.as_ref(), percent, clear_at);
        let entry = NewEntry { kind: legion_proto::EntryKind::Message, mission: info.mission.clone().map(String::from), to: Some(info.position.clone()), text, answers: None };
        self.post_as_legion(&info.deployment, entry, Some(cause)).ok();
    }

    /// Ends a session that has written its handoff note; handle_session_end
    /// starts its position again.
    pub fn end_for_fresh_start(self: &Arc<Self>, session_id: &str) {
        let mut state = self.state.lock().unwrap();
        let Some(session) = state.sessions.get_mut(session_id) else { return };
        let was_wrapped_up_mid_turn = session.wrap_up.is_some();
        let (deployment, position, mission) = (session.deployment.clone(), session.position.clone(), session.mission.clone().map(String::from));
        if let Err(error) = session.stop(RESTARTED_FRESH_REASON) {
            eprintln!("{LEGION}d: {error}");
        }
        drop(state);
        if was_wrapped_up_mid_turn {
            let text = format!("{position} ended its turn after being asked to wrap up: handing over to a fresh conversation");
            self.post_as_legion(&deployment, NewEntry { kind: legion_proto::EntryKind::Activity, mission, to: None, text, answers: None }, None).ok();
        }
    }

    /// An operator that ends a turn without reporting anything through its
    /// tools may have left a question or a result on its screen, which no
    /// one reads. Pass what it wrote to the commander.
    fn forward_unreported_turn(self: &Arc<Self>, info: &SessionInfo, turn_started_ms: i64, answer: &str, cause: Cause) {
        let reported_kinds = {
            let state = self.state.lock().unwrap();
            let Ok(store) = state.deployment_store(&info.deployment) else { return };
            let filter = legion_proto::LogFilter { position: Some(info.position.clone()), since_ms: Some(turn_started_ms), ..Default::default() };
            store
                .entries(&info.deployment, &filter)
                .unwrap_or_default()
                .into_iter()
                .filter(|entry| entry.from == info.position)
                .map(|entry| entry.kind)
                .collect::<Vec<_>>()
        };
        let Some(text) = unreported_turn_message(&info.position, &reported_kinds, answer) else { return };
        let entry = NewEntry { kind: legion_proto::EntryKind::Message, mission: info.mission.clone().map(String::from), to: Some(legion_proto::COMMANDER.into()), text, answers: None };
        self.post_as_legion(&info.deployment, entry, Some(cause)).ok();
    }

    /// What the add-on hands its session: entries addressed to its position
    /// that no session has had yet. None when legiond doesn't know the session.
    pub fn take_deliveries(&self, session_id: &str) -> Result<Option<Vec<String>>, String> {
        let (position, entries) = {
            let mut state = self.state.lock().unwrap();
            let Some(entries) = pending_entries(&state, session_id)? else { return Ok(None) };
            let session = &state.sessions[session_id];
            let (deployment, position) = (session.deployment.clone(), session.position.clone());
            mark_handed(&mut state, &deployment, session_id, &entries)?;
            (position, entries)
        };
        self.announce_delivered(&position, &entries);
        Ok(Some(entries.iter().map(delivery_text).collect()))
    }

    /// The mission a person or operator names, by its ID or the end of it.
    /// Holds the lock only while it looks.
    pub fn resolve_mission(&self, deployment_key: &str, mission_key: &str) -> Result<MissionId, String> {
        self.state.lock().unwrap().resolve_mission(deployment_key, mission_key)
    }
}
