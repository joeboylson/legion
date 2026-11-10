//! What Legion does on its own: when a session ends, when a session is
//! stuck starting or working a long while, when work stalls, when a
//! permission request goes unanswered, and when a mission is finished.

use std::{collections::HashMap, sync::{atomic::Ordering, Arc}, time::Duration};

use legion_proto::{role_of_position, EntryKind, LogFilter, NewEntry, Role, COMMANDER, HUMAN, LEGION, STRATEGIST};

use crate::{
    stalled_work::{stall_reminder, stalls, works_on_mission, MissionView, Stall},
    session_commands::{is_busy, StartRequest},
    setup::{read_operator, read_pipeline},
    check_ins::{check_in_request, is_check_in_due},
    context_handover::{commander_restart_prompt, fresh_start_prompt, newest_commander_handoff, HandoverPhase, COMMANDER_FULL_WHY},
    constants::{DEPLOYMENT_CLOSED_REASON, LEGIOND_STOPPED_REASON, MISSION_FINISHED_REASON, SECONDS_PER_MINUTE, COMMANDER_RESTART_GAP_MS, DEFAULT_OPERATOR_COPY_LIMIT, MAX_WORKAROUND_ATTEMPTS, SESSION_START_GRACE},
    daemon::Daemon,
    handoff_route::handoff_parts,
    naming::operator_of_position,
    sessions::Session,
    store::now_ms,
    terminal_key::TerminalKey,
};

const COMMANDER_ENDED_WHY: &str = "Your last session ended by itself, and Legion started you again.";

pub fn can_restart_commander(last_restart_ms: Option<i64>, now: i64) -> bool {
    last_restart_ms.is_none_or(|last| now - last >= COMMANDER_RESTART_GAP_MS)
}

/// A handover restart is dropped if the deployment was closed meanwhile: the close
/// overwrites the reason, and a reopen may already have started its own commander.
fn restarts_fresh(handover: HandoverPhase, stopped_because: Option<&str>, is_deployment_open: bool) -> bool {
    handover == HandoverPhase::Restarting && is_deployment_open && stopped_because != Some(DEPLOYMENT_CLOSED_REASON)
}

fn entry(kind: EntryKind, to: Option<&str>, mission: Option<u32>, text: String) -> NewEntry {
    NewEntry { kind, mission, to: to.map(String::from), text, answers: None }
}

/// Ends every session working on the mission, on purpose: none of them is
/// treated as a crash or brought back.
pub fn end_mission_sessions(sessions: &mut HashMap<String, Session>, deployment_id: &str, mission: u32) -> Result<(), String> {
    sessions
        .values_mut()
        .filter(|session| session.deployment == deployment_id && session.mission == Some(mission))
        .try_for_each(|session| session.stop(MISSION_FINISHED_REASON))
}

/// A session Legion stopped says why, never an exit status: the kill made it up.
pub fn ended_text(position: &str, stopped_because: Option<&str>, how_it_ended: &str) -> String {
    match stopped_because {
        Some(reason) => format!("{position}'s session stopped ({reason})"),
        None => format!("{position}'s session ended ({how_it_ended})"),
    }
}

pub fn minutes_label(minutes: u64) -> String {
    match minutes {
        1 => "1 minute".into(),
        _ => format!("{minutes} minutes"),
    }
}

/// What the operator and the commander hear when a permission request is refused.
pub fn refusal_messages(position: &str, timeout_minutes: u64, request: &str) -> (String, String) {
    let waited = minutes_label(timeout_minutes);
    let to_operator = format!(
        "Your permission request was refused: no one answered in {waited} ({request}). Find a way around it, working closely with the commander: at most {MAX_WORKAROUND_ATTEMPTS} attempts. After that, the mission goes on as best it can without it, and the gap goes in its result; if it can't go on without it, report it blocked."
    );
    let to_commander = format!(
        "{position}'s permission request was refused after {waited} with no answer ({request}). Allow it at most {MAX_WORKAROUND_ATTEMPTS} workaround attempts."
    );
    (to_operator, to_commander)
}

/// Not yet told, and still starting past the grace time. A session that
/// reports itself stays "starting" for good, and has no trust question.
fn is_stuck_starting(activity: legion_proto::Activity, reports_itself: bool, is_reported_stuck: bool, waited: Duration) -> bool {
    activity == legion_proto::Activity::Starting && !reports_itself && !is_reported_stuck && waited >= SESSION_START_GRACE
}

pub fn stuck_starting_text(position: &str) -> String {
    let grace = SESSION_START_GRACE.as_secs();
    format!(
        "{position}'s session hasn't started after {grace} seconds. It's likely waiting on a question Legion can't see, such as whether to trust the folder. Look with `legion session watch --position {position}` and answer with `legion session key --position {position}`."
    )
}

impl Daemon {
    /// If no one asked for the session to end, the commander starts again (at
    /// most once per gap), or hears that its operator's session ended.
    pub fn handle_session_end(self: &Arc<Self>, session: &Session, how_it_ended: &str) {
        self.announce_session(&legion_proto::SessionInfo { activity: legion_proto::Activity::Ended, ..session.info() });
        // Said in the log so the next session of the position carries over what this one hadn't taken.
        let cut_off_by_shutdown = self.is_shutting_down.load(Ordering::SeqCst).then_some(LEGIOND_STOPPED_REASON);
        let ended_text = ended_text(&session.position, session.stopped_because.as_deref().or(cut_off_by_shutdown), how_it_ended);
        self.post_legion_entry(&session.deployment, entry(EntryKind::SessionEnded, Some(&session.position), session.mission, ended_text));
        let is_deployment_open = self.state.lock().unwrap().find_open_deployment(&session.deployment).is_ok();
        if restarts_fresh(session.handover, session.stopped_because.as_deref(), is_deployment_open) {
            return self.start_fresh(session);
        }
        // The strategist isn't the commander's to start; Legion's timer brings it back.
        if session.is_stopping() || !is_deployment_open || session.position == STRATEGIST {
            return;
        }
        if session.position != COMMANDER {
            let holding = session.mission.map(|mission| format!(" while holding mission {mission}")).unwrap_or_default();
            let text = format!("{}'s session ended by itself{holding}. Start it again if there's still work for it.", session.position);
            self.post_legion_entry(&session.deployment, entry(EntryKind::Message, Some(COMMANDER), session.mission, text));
            return;
        }
        let now = now_ms();
        let may_restart = {
            let mut state = self.state.lock().unwrap();
            let may_restart = can_restart_commander(state.commander_restarted_at.get(&session.deployment).copied(), now);
            if may_restart {
                state.commander_restarted_at.insert(session.deployment.clone(), now);
            }
            may_restart
        };
        if !may_restart {
            let text = "the commander ended by itself again soon after a restart, so Legion left it down. Close the deployment and reopen it to bring it back: `legion deployment close`, then `legion deployment reopen`.";
            self.post_legion_entry(&session.deployment, entry(EntryKind::Note, Some(HUMAN), None, text.into()));
            return;
        }
        let first_prompt = self.commander_restart_prompt(&session.deployment, COMMANDER_ENDED_WHY);
        let restart_entry = match self.start_session(&session.deployment, COMMANDER, None, LEGION, Some(first_prompt)) {
            Ok(_) => entry(EntryKind::Note, None, None, "the commander ended by itself; Legion started it again".into()),
            Err(error) => entry(EntryKind::Note, Some(HUMAN), None, format!("the commander ended by itself, and starting it again failed: {error}")),
        };
        self.post_legion_entry(&session.deployment, restart_entry);
    }

    /// The first prompt of a commander started again: `why`, then its newest
    /// handoff note from the deployment log.
    pub fn commander_restart_prompt(&self, deployment_key: &str, why: &str) -> String {
        let entries = {
            let state = self.state.lock().unwrap();
            let Ok((folder_index, deployment)) = state.find_deployment(deployment_key) else { return commander_restart_prompt(why, None) };
            let filter = LogFilter { position: Some(COMMANDER.into()), kinds: Some(vec![EntryKind::Note]), ..Default::default() };
            state.folders[folder_index].store.entries(&deployment.id, &filter).unwrap_or_default()
        };
        commander_restart_prompt(why, newest_commander_handoff(&entries))
    }

    /// Starts a position again, under the same name, after it handed over a full conversation.
    fn start_fresh(self: &Arc<Self>, session: &Session) {
        let mission = if session.position == COMMANDER { None } else { session.mission };
        let first_prompt = match session.position == COMMANDER {
            true => self.commander_restart_prompt(&session.deployment, COMMANDER_FULL_WHY),
            false => fresh_start_prompt(mission),
        };
        let request = StartRequest {
            operator: operator_of_position(&session.position),
            mission,
            part: session.part,
            position: Some(&session.position),
            starter: LEGION,
            first_prompt: Some(first_prompt),
        };
        let fresh_entry = match self.start_session_on(&session.deployment, request) {
            Ok(_) => entry(EntryKind::Note, None, session.mission, format!("{}'s conversation was full; Legion started it again fresh", session.position)),
            Err(error) => entry(EntryKind::Note, Some(HUMAN), session.mission, format!("couldn't start {} again after its handover: {error}", session.position)),
        };
        self.post_legion_entry(&session.deployment, fresh_entry);
    }

    /// Tells the admin about sessions whose add-on hasn't reported in time,
    /// once each.
    pub fn report_sessions_stuck_starting(&self) {
        let stuck: Vec<(legion_proto::SessionInfo, Option<u32>)> = {
            let mut state = self.state.lock().unwrap();
            state
                .sessions
                .values_mut()
                .filter(|session| is_stuck_starting(session.activity, session.reports_itself, session.is_reported_stuck, session.started_at.elapsed()))
                .map(|session| {
                    session.is_reported_stuck = true;
                    (session.info(), session.mission)
                })
                .collect()
        };
        stuck.into_iter().for_each(|(info, mission)| {
            self.announce_session(&info);
            self.post_legion_entry(&info.deployment, entry(EntryKind::Note, Some(HUMAN), mission, stuck_starting_text(&info.position)));
        });
    }

    /// Asks the commander to look in on each operator that has been working
    /// a long while.
    pub fn ask_commander_to_check_in(&self) {
        let now = now_ms();
        let due: Vec<(String, String, Option<u32>, i64)> = {
            let mut state = self.state.lock().unwrap();
            state
                .sessions
                .values_mut()
                .filter(|session| role_of_position(&session.position) == Role::Operator && session.activity == legion_proto::Activity::Busy)
                .filter(|session| is_check_in_due(session.turn_started_ms, session.last_check_in_ms, now))
                .map(|session| {
                    session.last_check_in_ms = Some(now);
                    let working_ms = now - session.turn_started_ms.unwrap_or(now);
                    (session.deployment.clone(), session.position.clone(), session.mission, working_ms)
                })
                .collect()
        };
        due.into_iter().for_each(|(deployment, position, mission, working_ms)| {
            self.post_legion_entry(&deployment, entry(EntryKind::Message, Some(COMMANDER), mission, check_in_request(&position, mission, working_ms)));
        });
    }

    /// Tells each idle commander about work it has lost track of, once each.
    pub fn point_out_stalled_work(&self) {
        let now = now_ms();
        let reminders: Vec<(String, String)> = {
            let mut state = self.state.lock().unwrap();
            let idle_commanders: Vec<String> = state
                .sessions
                .values()
                .filter(|session| session.position == COMMANDER && session.activity == legion_proto::Activity::Idle)
                .map(|session| session.deployment.clone())
                .collect();
            let found: Vec<(String, String, Vec<Stall>)> = idle_commanders
                .iter()
                .filter_map(|deployment_id| {
                    let (folder_index, deployment) = state.find_open_deployment(deployment_id).ok()?;
                    let folder = &state.folders[folder_index];
                    let (pipeline, _) = read_pipeline(&folder.path, &deployment.pipeline).ok()?;
                    let deployment_sessions: Vec<&Session> = state.sessions.values().filter(|session| &session.deployment == deployment_id).collect();
                    // With no first step, the commander may start anyone on a waiting mission.
                    let starters: Vec<String> = pipeline.first.clone().map_or_else(|| pipeline.operators.clone(), |first| vec![first]);
                    let has_room = |operator: &String| {
                        let limit = read_operator(&folder.path, operator).ok().and_then(|read| read.config.limit).unwrap_or(DEFAULT_OPERATOR_COPY_LIMIT);
                        let copies: Vec<&&Session> = deployment_sessions.iter().filter(|session| &operator_of_position(&session.position) == operator).collect();
                        copies.len() < limit as usize || copies.iter().any(|session| session.activity == legion_proto::Activity::Idle)
                    };
                    let first_has_room = starters.iter().any(has_room);
                    let missions: Vec<MissionView> = folder
                        .store
                        .missions(deployment_id)
                        .ok()?
                        .into_iter()
                        .map(|mission| {
                            let handoffs = LogFilter { mission: Some(mission.number), kinds: Some(vec![EntryKind::Handoff]), ..Default::default() };
                            let latest_handoff = folder.store.entries(deployment_id, &handoffs).ok().and_then(|entries| entries.last().cloned());
                            let handed_off_at_ms = latest_handoff.as_ref().map(|entry| entry.at_ms);
                            let next_operators: Vec<String> = latest_handoff
                                .as_ref()
                                .and_then(|entry| handoff_parts(&entry.text))
                                .map(|(next, _)| next.into_iter().map(String::from).collect())
                                .unwrap_or_default();
                            let is_handed_to_running = deployment_sessions.iter().any(|session| {
                                !session.is_stopping() && next_operators.iter().any(|next| next == operator_of_position(&session.position))
                            });
                            MissionView {
                                handed_to: (!next_operators.is_empty()).then(|| next_operators.join(", ")),
                                is_handed_to_running,
                                number: mission.number,
                                status: mission.status,
                                handed_off_at_ms,
                                is_being_worked: deployment_sessions.iter().any(|session| {
                                    session.mission == Some(mission.number) && works_on_mission(is_busy(session.activity), session.turn_started_ms, handed_off_at_ms)
                                }),
                            }
                        })
                        .collect();
                    let starter = pipeline.first.unwrap_or_else(|| "an operator".to_string());
                    Some((deployment_id.clone(), starter, stalls(&missions, first_has_room, now)))
                })
                .collect();
            found
                .into_iter()
                .filter_map(|(deployment_id, first, found_stalls)| {
                    let fresh: Vec<Stall> = found_stalls
                        .into_iter()
                        .filter(|stall| state.stalls_pointed_out.insert(format!("{deployment_id}:{}", stall.key())))
                        .collect();
                    (!fresh.is_empty()).then(|| (deployment_id, stall_reminder(&fresh, &first)))
                })
                .collect()
        };
        reminders.into_iter().for_each(|(deployment_id, text)| {
            self.post_legion_entry(&deployment_id, entry(EntryKind::Message, Some(COMMANDER), None, text));
        });
    }

    /// Refuses permission requests no one has answered in time, and tells
    /// the operator and the commander how to go on without them.
    pub fn refuse_unanswered_permissions(&self) {
        let timeout_minutes = match self.machine_settings() {
            Ok(settings) => settings.permission_timeout_minutes,
            Err(error) => return eprintln!("{LEGION}d: {error}"),
        };
        let timeout = Duration::from_secs(timeout_minutes * SECONDS_PER_MINUTE);
        let refused: Vec<(String, String, Option<u32>, String)> = {
            let mut state = self.state.lock().unwrap();
            state
                .sessions
                .values_mut()
                .filter(|session| session.permission_asked_at.is_some_and(|asked_at| asked_at.elapsed() >= timeout))
                .map(|session| {
                    session.permission_asked_at = None;
                    // Escape answers the question with no.
                    let pressed = session.press_key(TerminalKey::Escape);
                    if let Err(error) = pressed {
                        eprintln!("{LEGION}d: {error}");
                    }
                    (session.deployment.clone(), session.position.clone(), session.mission, session.detail.clone().unwrap_or_default())
                })
                .collect()
        };
        refused.into_iter().for_each(|(deployment_id, position, mission, request)| {
            let (to_operator, to_commander) = refusal_messages(&position, timeout_minutes, &request);
            self.post_legion_entry(&deployment_id, entry(EntryKind::Message, Some(&position), mission, to_operator));
            self.post_legion_entry(&deployment_id, entry(EntryKind::Message, Some(COMMANDER), mission, to_commander));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{DEPLOYMENT_CLOSED_REASON, PART_REMOVED_REASON, RESTARTED_FRESH_REASON, STOPPED_ON_REQUEST_REASON};

    #[test]
    fn a_session_legion_stopped_says_why_and_no_exit_status() {
        for reason in [MISSION_FINISHED_REASON, RESTARTED_FRESH_REASON, STOPPED_ON_REQUEST_REASON, DEPLOYMENT_CLOSED_REASON, PART_REMOVED_REASON] {
            for how_it_ended in ["exit status 1", "exit status 129: boom"] {
                let text = ended_text("builder", Some(reason), how_it_ended);
                assert_eq!(text, format!("builder's session stopped ({reason})"));
                assert!(!text.contains("exit status"));
            }
        }
    }

    #[test]
    fn a_handover_restart_is_dropped_once_the_deployment_was_closed() {
        let restarting = HandoverPhase::Restarting;
        assert!(restarts_fresh(restarting, Some(RESTARTED_FRESH_REASON), true));
        assert!(!restarts_fresh(restarting, Some(DEPLOYMENT_CLOSED_REASON), true), "closed, then reopened");
        assert!(!restarts_fresh(restarting, Some(RESTARTED_FRESH_REASON), false));
        assert!(!restarts_fresh(HandoverPhase::default(), None, true));
    }

    #[test]
    fn a_session_that_ended_on_its_own_keeps_its_status() {
        assert_eq!(ended_text("builder", None, "exit status 1: boom"), "builder's session ended (exit status 1: boom)");
    }

    #[test]
    fn only_a_session_with_an_add_on_is_reported_stuck_starting() {
        let starting = legion_proto::Activity::Starting;
        assert!(is_stuck_starting(starting, false, false, SESSION_START_GRACE));
        assert!(!is_stuck_starting(starting, true, false, SESSION_START_GRACE * 10), "a template session is never stuck before it starts");
        assert!(!is_stuck_starting(starting, false, true, SESSION_START_GRACE), "told once");
        assert!(!is_stuck_starting(starting, false, false, SESSION_START_GRACE / 2));
        assert!(!is_stuck_starting(legion_proto::Activity::Busy, false, false, SESSION_START_GRACE));
    }

    #[test]
    fn a_commander_restarts_once_per_gap() {
        assert!(can_restart_commander(None, 0));
        assert!(!can_restart_commander(Some(1_000), 1_000 + COMMANDER_RESTART_GAP_MS - 1));
        assert!(can_restart_commander(Some(1_000), 1_000 + COMMANDER_RESTART_GAP_MS));
    }

    #[test]
    fn refusals_tell_both_sides_the_attempt_limit() {
        let (to_operator, to_commander) = refusal_messages("builder", 30, "Bash: rm -rf build");
        assert!(to_operator.contains("30 minutes") && to_operator.contains("Bash: rm -rf build"));
        assert!(refusal_messages("builder", 1, "x").1.contains("after 1 minute with"));
        assert!(to_operator.contains(&format!("at most {MAX_WORKAROUND_ATTEMPTS} attempts")));
        assert!(to_commander.starts_with("builder's permission request"));
    }

    #[test]
    fn a_stuck_session_tells_the_human_how_to_look() {
        let text = stuck_starting_text("planner");
        assert!(text.contains("legion session watch --position planner") && text.contains("legion session key --position planner"));
    }
}
