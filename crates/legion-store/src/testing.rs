//! The behavior every store adapter must show, one function per behavior,
//! each given a fresh, empty store. An adapter runs them all with
//! `legion_store::store_behavior_tests!(its_fresh_store())` in its tests, so
//! a new behavior here reaches every adapter at once.

use legion_proto::{
    new_envelope_id, Action, Actor, Body, Decider, Decision, DecisionKind, DecisionOption, DecisionOutcome, Deployment, Entry, EntryKind, Envelope, HandoffSituation, Judgment, JudgmentReason, LogFilter, MissionId,
    MissionStatus, NewEntry, Part, Subject, Via,
};
use ulid::Ulid;

use crate::{
    clock::now_ms,
    record_days::day_of,
    records::{DecisionRecord, PartCheckout, ReaderPlace, RecordedEnvelope, RunningSession, Worktree, RECORD_START},
    session_endings::{ended_text, LEGIOND_STOPPED_REASON, RESTARTED_FRESH_REASON},
    store::Store,
};

/// The deployment most behaviors work in.
const DEPLOYMENT_ID: &str = "r";
/// An ending that leaves the position's work behind, unlike a handover or legiond stopping.
const STOPPED_FOR_GOOD_REASON: &str = "stopped for good";

/// Expands to one `#[test]` per behavior, each on its own fresh store.
#[macro_export]
macro_rules! store_behavior_tests {
    ($fresh_store:expr) => {
        $crate::store_behavior_tests!(
            @each $fresh_store;
            parts_are_kept_by_mission_and_marked_merged,
            deleting_a_deployment_leaves_the_others,
            a_deployment_is_renamed_repiped_closed_and_reopened,
            entries_come_back_in_order,
            an_entry_keeps_what_it_was_given,
            an_entry_is_found_only_in_its_own_deployment,
            entries_are_filtered,
            delivery_happens_once,
            an_entry_put_back_is_delivered_again,
            a_pause_note_reaches_only_the_session_that_held_the_mission,
            a_resume_replaces_only_its_own_missions_pause_note,
            a_fresh_session_after_a_stop_and_resume_gets_no_old_pause_note,
            a_session_on_no_mission_gets_every_pause_note_sent_to_it,
            a_session_on_a_mission_gets_no_entry_tagged_with_another,
            a_fresh_session_gets_nothing_an_earlier_one_left_but_what_came_while_none_ran,
            a_fresh_session_on_another_mission_gets_nothing_the_position_left_behind,
            an_end_logged_before_ends_named_their_position_still_counts,
            a_handover_restart_carries_over_what_the_old_session_had_not_taken,
            a_legiond_restart_carries_over_what_the_cut_off_session_had_not_taken,
            a_message_sent_before_the_first_session_starts_is_kept,
            missions_are_tracked_by_id_in_the_order_they_were_made,
            a_missions_standing_comes_from_its_entries,
            a_worktree_is_kept_and_marked_removed,
            a_running_session_is_kept_until_it_ends,
            a_new_session_in_a_position_replaces_the_old_one,
            recent_entries_of_a_kind_come_from_every_deployment,
            the_record_comes_back_in_the_order_it_was_written,
            the_record_is_read_on_from_a_place,
            a_recorded_envelope_is_found_whole_by_its_id,
            a_repeated_envelope_is_recorded_once,
            deleting_a_deployment_deletes_its_record,
            the_record_is_counted_by_day_and_forgotten_from_its_start,
            a_readers_place_is_kept_and_replaced,
            a_decision_is_kept_whole_and_open,
            a_decision_is_judged_and_judged_again,
            decisions_are_found_by_mission,
            a_repeated_decision_is_kept_once,
            judging_an_unknown_decision_fails,
            deleting_a_deployment_deletes_its_decisions,
        );
    };
    (@each $fresh_store:expr; $($behavior:ident),* $(,)?) => {
        $(
            #[test]
            fn $behavior() {
                let store = $fresh_store;
                $crate::testing::$behavior(&store);
            }
        )*
    };
}

/// How many envelopes a behavior reads at most at once: more than it writes.
const RECORD_READ_LIMIT: usize = 100;

/// A made-up mission ID, the same each time for the same number.
pub fn test_mission_id(number: u32) -> MissionId {
    MissionId::new(format!("01JA2B3C4D5E6F7G8H9J{number:06}"))
}

fn deployment(id: &str, started_ms: i64) -> Deployment {
    Deployment { id: id.into(), name: format!("deployment {id}"), folder: String::new(), pipeline: "feature".into(), started_ms, closed_ms: None }
}

fn with_deployment(store: &dyn Store) -> &dyn Store {
    store.add_deployment(&deployment(DEPLOYMENT_ID, 1)).unwrap();
    store
}

fn note(text: &str) -> NewEntry {
    NewEntry { kind: EntryKind::Note, mission: None, to: None, text: text.into(), answers: None }
}

fn post(store: &dyn Store, from: &str, kind: EntryKind, mission_seed: Option<u32>, to: Option<&str>) -> Entry {
    let mission = mission_seed.map(|seed| test_mission_id(seed).into());
    store.add_entry(DEPLOYMENT_ID, from, &NewEntry { kind, mission, to: to.map(String::from), ..note("n") }).unwrap()
}

fn start(store: &dyn Store, position: &str, mission_seed: u32) {
    post(store, position, EntryKind::SessionStarted, Some(mission_seed), None);
}

fn end(store: &dyn Store, position: &str, mission_seed: u32) {
    post(store, "legion", EntryKind::SessionEnded, Some(mission_seed), Some(position));
}

fn end_because(store: &dyn Store, position: &str, mission_seed: u32, reason: &str) {
    let ended = NewEntry { kind: EntryKind::SessionEnded, mission: Some(test_mission_id(mission_seed).into()), to: Some(position.into()), ..note(&ended_text(position, Some(reason), "")) };
    store.add_entry(DEPLOYMENT_ID, "legion", &ended).unwrap();
}

fn ids_of(entries: Vec<Entry>) -> Vec<i64> {
    entries.into_iter().map(|entry| entry.id).collect()
}

fn texts_of(entries: Vec<Entry>) -> Vec<String> {
    entries.into_iter().map(|entry| entry.text).collect()
}

fn waiting(store: &dyn Store, position: &str, mission_seed: Option<u32>) -> Vec<i64> {
    ids_of(store.undelivered_entries(DEPLOYMENT_ID, position, mission_seed.map(test_mission_id).as_ref()).unwrap())
}

fn running(position: &str, session_id: &str) -> RunningSession {
    RunningSession { deployment: DEPLOYMENT_ID.into(), position: position.into(), mission: Some(test_mission_id(2)), part: None, session_id: session_id.into() }
}

pub fn parts_are_kept_by_mission_and_marked_merged(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_mission(&test_mission_id(3), DEPLOYMENT_ID, "Pages", "/m/3.md").unwrap();
    let checkout = |number: u32| PartCheckout {
        part: Part { mission: test_mission_id(3), number, brief: format!("part {number}"), is_merged: false },
        path: format!("/wt/3-part-{number}"),
        branch: format!("mission/3--part-{number}"),
    };
    store.add_part(&checkout(2)).unwrap();
    store.add_part(&checkout(1)).unwrap();
    store.mark_part_merged(&test_mission_id(3), 2).unwrap();
    let parts = store.parts(&test_mission_id(3)).unwrap();
    assert_eq!(parts[0], checkout(1));
    assert_eq!(parts.iter().map(|checkout| (checkout.part.number, checkout.part.is_merged)).collect::<Vec<_>>(), [(1, false), (2, true)]);
    assert!(store.parts(&test_mission_id(4)).unwrap().is_empty());
}

pub fn deleting_a_deployment_leaves_the_others(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_deployment(&deployment("o", 2)).unwrap();
    store.add_mission(&test_mission_id(1), DEPLOYMENT_ID, "Gone", "/m/1.md").unwrap();
    store.add_mission(&test_mission_id(2), "o", "Kept", "/m/2.md").unwrap();
    store.add_entry(DEPLOYMENT_ID, "admin", &note("gone")).unwrap();
    store.add_entry("o", "admin", &note("kept")).unwrap();
    assert!(store.delete_deployment(DEPLOYMENT_ID).is_err(), "an open deployment's log stays");
    assert_eq!(store.missions(DEPLOYMENT_ID).unwrap().len(), 1, "and nothing else went either");
    store.close_deployment(DEPLOYMENT_ID, 5).unwrap();
    store.delete_deployment(DEPLOYMENT_ID).unwrap();
    assert_eq!(store.deployments().unwrap().iter().map(|deployment| deployment.id.as_str()).collect::<Vec<_>>(), vec!["o"]);
    assert!(store.missions(DEPLOYMENT_ID).unwrap().is_empty());
    assert_eq!(store.missions("o").unwrap().len(), 1);
    assert_eq!(store.entries("o", &LogFilter::default()).unwrap().len(), 1);
    assert!(store.entries(DEPLOYMENT_ID, &LogFilter::default()).unwrap().is_empty());
}

pub fn a_deployment_is_renamed_repiped_closed_and_reopened(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_deployment(&deployment("later", 2)).unwrap();
    store.rename_deployment(DEPLOYMENT_ID, "renamed").unwrap();
    store.set_deployment_pipeline(DEPLOYMENT_ID, "bugfix").unwrap();
    store.close_deployment(DEPLOYMENT_ID, 42).unwrap();
    let closed = &store.deployments().unwrap()[0];
    assert_eq!((closed.id.as_str(), closed.name.as_str(), closed.pipeline.as_str(), closed.closed_ms), (DEPLOYMENT_ID, "renamed", "bugfix", Some(42)), "oldest first");
    store.reopen_deployment(DEPLOYMENT_ID).unwrap();
    assert_eq!(store.deployments().unwrap()[0].closed_ms, None);
    assert_eq!(store.deployments().unwrap()[1].name, "deployment later", "the other is untouched");
}

pub fn entries_come_back_in_order(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_entry(DEPLOYMENT_ID, "builder", &note("one")).unwrap();
    store.add_entry(DEPLOYMENT_ID, "builder", &note("two")).unwrap();
    assert_eq!(texts_of(store.entries(DEPLOYMENT_ID, &LogFilter::default()).unwrap()), vec!["one", "two"]);
}

pub fn an_entry_keeps_what_it_was_given(store: &dyn Store) {
    let store = with_deployment(store);
    let question = post(store, "builder", EntryKind::Question, Some(1), Some("human"));
    let answer = NewEntry { kind: EntryKind::Answer, mission: Some(test_mission_id(1).into()), to: Some("builder".into()), text: "yes".into(), answers: Some(question.id) };
    let added = store.add_entry(DEPLOYMENT_ID, "human", &answer).unwrap();
    assert!(added.id > question.id, "IDs count up");
    assert!(added.at_ms > 0, "stamped with the time");
    assert_eq!(
        (added.deployment.as_str(), added.from.as_str(), added.to.as_deref(), added.kind, added.text.as_str(), added.answers, added.mission),
        (DEPLOYMENT_ID, "human", Some("builder"), EntryKind::Answer, "yes", Some(question.id), Some(test_mission_id(1)))
    );
    let found = store.entry(DEPLOYMENT_ID, added.id).unwrap().unwrap();
    assert_eq!((found.id, found.at_ms, found.text), (added.id, added.at_ms, added.text));
}

pub fn an_entry_is_found_only_in_its_own_deployment(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_deployment(&deployment("o", 2)).unwrap();
    let added = store.add_entry(DEPLOYMENT_ID, "builder", &note("here")).unwrap();
    assert!(store.entry("o", added.id).unwrap().is_none());
    assert!(store.entry(DEPLOYMENT_ID, added.id + 1).unwrap().is_none());
    assert_eq!(store.entry(DEPLOYMENT_ID, added.id).unwrap().map(|entry| entry.text).as_deref(), Some("here"));
}

pub fn entries_are_filtered(store: &dyn Store) {
    let store = with_deployment(store);
    let question = post(store, "builder", EntryKind::Question, Some(1), Some("human"));
    let open = post(store, "planner", EntryKind::Question, Some(2), Some("human"));
    let answer = NewEntry { kind: EntryKind::Answer, to: Some("builder".into()), answers: Some(question.id), ..note("yes") };
    store.add_entry(DEPLOYMENT_ID, "human", &answer).unwrap();
    let on_mission_1 = LogFilter { mission: Some(test_mission_id(1).into()), ..Default::default() };
    assert_eq!(ids_of(store.entries(DEPLOYMENT_ID, &on_mission_1).unwrap()), [question.id]);
    let open_questions = LogFilter { open_questions: true, ..Default::default() };
    assert_eq!(ids_of(store.entries(DEPLOYMENT_ID, &open_questions).unwrap()), [open.id]);
}

pub fn delivery_happens_once(store: &dyn Store) {
    let store = with_deployment(store);
    let message = NewEntry { kind: EntryKind::Message, to: Some("reviewer".into()), ..note("look") };
    let added = store.add_entry(DEPLOYMENT_ID, "builder", &message).unwrap();
    store.add_entry(DEPLOYMENT_ID, "builder", &NewEntry { to: Some("reviewer".into()), ..note("not delivered") }).unwrap();
    assert_eq!(store.undelivered_entries(DEPLOYMENT_ID, "reviewer", None).unwrap().len(), 1);
    store.mark_delivered(&[added.id]).unwrap();
    store.mark_delivered(&[added.id]).unwrap();
    assert!(store.undelivered_entries(DEPLOYMENT_ID, "reviewer", None).unwrap().is_empty());
}

pub fn an_entry_put_back_is_delivered_again(store: &dyn Store) {
    let store = with_deployment(store);
    let first = post(store, "commander", EntryKind::Message, None, Some("builder"));
    let second = post(store, "commander", EntryKind::Message, None, Some("builder"));
    store.mark_delivered(&[first.id, second.id]).unwrap();
    store.mark_undelivered(&[second.id]).unwrap();
    assert_eq!(waiting(store, "builder", None), [second.id]);
}

// Claude's add-on and OpenCode's push both read through `undelivered_entries`.
pub fn a_pause_note_reaches_only_the_session_that_held_the_mission(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    start(store, "shipper-2", 58);
    let for_57 = post(store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
    let for_58 = post(store, "commander", EntryKind::Paused, Some(58), Some("shipper-2"));
    assert_eq!(waiting(store, "shipper", Some(57)), vec![for_57.id]);
    assert_eq!(waiting(store, "shipper-2", Some(58)), vec![for_58.id]);
    assert!(waiting(store, "shipper-2", Some(57)).is_empty(), "another mission's note");
}

pub fn a_resume_replaces_only_its_own_missions_pause_note(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    start(store, "shipper-2", 58);
    post(store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
    let for_58 = post(store, "commander", EntryKind::Paused, Some(58), Some("shipper-2"));
    post(store, "human", EntryKind::Resumed, Some(57), Some("commander"));
    assert!(waiting(store, "shipper", Some(57)).is_empty());
    assert_eq!(waiting(store, "shipper-2", Some(58)), vec![for_58.id]);
}

pub fn a_fresh_session_after_a_stop_and_resume_gets_no_old_pause_note(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    start(store, "shipper-2", 58);
    post(store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
    post(store, "commander", EntryKind::Paused, Some(58), Some("shipper-2"));
    end(store, "shipper", 57);
    end(store, "shipper-2", 58);
    post(store, "human", EntryKind::Resumed, Some(57), Some("commander"));
    start(store, "shipper", 57);
    start(store, "shipper-2", 58);
    assert!(waiting(store, "shipper", Some(57)).is_empty());
    assert!(waiting(store, "shipper-2", Some(58)).is_empty(), "started fresh after the pause, with no resume of 58");
    assert!(waiting(store, "shipper", Some(58)).is_empty());
}

pub fn a_session_on_no_mission_gets_every_pause_note_sent_to_it(store: &dyn Store) {
    let store = with_deployment(store);
    let unheld = post(store, "human", EntryKind::Paused, Some(57), Some("commander"));
    assert_eq!(waiting(store, "commander", None), vec![unheld.id]);
}

pub fn a_session_on_a_mission_gets_no_entry_tagged_with_another(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper-2", 58);
    let answer = post(store, "human", EntryKind::Answer, Some(59), Some("shipper-2"));
    let own = post(store, "human", EntryKind::Message, Some(58), Some("shipper-2"));
    let untagged = post(store, "human", EntryKind::Message, None, Some("shipper-2"));
    assert_eq!(waiting(store, "shipper-2", Some(58)), vec![own.id, untagged.id]);
    assert_eq!(waiting(store, "shipper-2", Some(59)), vec![answer.id, untagged.id]);
}

pub fn a_fresh_session_gets_nothing_an_earlier_one_left_but_what_came_while_none_ran(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    post(store, "commander", EntryKind::Message, Some(57), Some("shipper"));
    end(store, "shipper", 57);
    let sent_between = post(store, "commander", EntryKind::Message, Some(57), Some("shipper"));
    start(store, "shipper", 57);
    let for_now = post(store, "commander", EntryKind::Message, Some(57), Some("shipper"));
    assert_eq!(waiting(store, "shipper", Some(57)), vec![sent_between.id, for_now.id]);
}

pub fn a_fresh_session_on_another_mission_gets_nothing_the_position_left_behind(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    post(store, "commander", EntryKind::Message, None, Some("shipper"));
    end(store, "shipper", 57);
    start(store, "shipper", 58);
    assert!(waiting(store, "shipper", Some(58)).is_empty());
}

pub fn an_end_logged_before_ends_named_their_position_still_counts(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    let on_57 = Some(String::from(test_mission_id(57)));
    store.add_entry(DEPLOYMENT_ID, "legion", &NewEntry { kind: EntryKind::SessionEnded, mission: on_57.clone(), to: None, ..note("shipper's session stopped (stopped on request)") }).unwrap();
    store.add_entry(DEPLOYMENT_ID, "legion", &NewEntry { kind: EntryKind::SessionEnded, mission: on_57, to: None, ..note("shipper-2's session ended (exit status 1)") }).unwrap();
    let sent_while_idle = post(store, "commander", EntryKind::Message, Some(58), Some("shipper"));
    start(store, "shipper", 58);
    assert_eq!(waiting(store, "shipper", Some(58)), vec![sent_while_idle.id]);
}

pub fn a_handover_restart_carries_over_what_the_old_session_had_not_taken(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    let pause = post(store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
    end_because(store, "shipper", 57, RESTARTED_FRESH_REASON);
    start(store, "shipper", 57);
    assert_eq!(waiting(store, "shipper", Some(57)), vec![pause.id]);
    end_because(store, "shipper", 57, STOPPED_FOR_GOOD_REASON);
    start(store, "shipper", 57);
    assert!(waiting(store, "shipper", Some(57)).is_empty(), "a stop after the handover still leaves it behind");
}

pub fn a_legiond_restart_carries_over_what_the_cut_off_session_had_not_taken(store: &dyn Store) {
    let store = with_deployment(store);
    start(store, "shipper", 57);
    let pause = post(store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
    end_because(store, "shipper", 57, LEGIOND_STOPPED_REASON);
    start(store, "shipper", 57);
    assert_eq!(waiting(store, "shipper", Some(57)), vec![pause.id]);
}

pub fn a_message_sent_before_the_first_session_starts_is_kept(store: &dyn Store) {
    let store = with_deployment(store);
    let message = post(store, "commander", EntryKind::Message, Some(57), Some("shipper"));
    start(store, "shipper", 57);
    assert_eq!(waiting(store, "shipper", Some(57)), vec![message.id]);
}

pub fn missions_are_tracked_by_id_in_the_order_they_were_made(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_mission(&test_mission_id(2), DEPLOYMENT_ID, "Then this", "/m/2.md").unwrap();
    store.add_mission(&test_mission_id(1), DEPLOYMENT_ID, "Do it", "/m/1.md").unwrap();
    let started = NewEntry { kind: EntryKind::SessionStarted, mission: Some(test_mission_id(1).into()), ..note("go") };
    store.add_entry(DEPLOYMENT_ID, "builder", &started).unwrap();
    let mission = store.mission(DEPLOYMENT_ID, &test_mission_id(1)).unwrap();
    assert_eq!((mission.title.as_str(), mission.file.as_str(), mission.deployment.as_str()), ("Do it", "/m/1.md", DEPLOYMENT_ID));
    assert_eq!(mission.holder.as_deref(), Some("builder"));
    assert!(store.mission(DEPLOYMENT_ID, &test_mission_id(9)).is_err());
    assert_eq!(store.mission_ids(DEPLOYMENT_ID).unwrap(), [test_mission_id(1), test_mission_id(2)]);
}

pub fn a_missions_standing_comes_from_its_entries(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_mission(&test_mission_id(1), DEPLOYMENT_ID, "One", "/m/1.md").unwrap();
    store.add_mission(&test_mission_id(2), DEPLOYMENT_ID, "Two", "/m/2.md").unwrap();
    post(store, "builder", EntryKind::SessionStarted, Some(1), None);
    post(store, "builder", EntryKind::Handoff, Some(1), Some("reviewer"));
    let statuses: Vec<MissionStatus> = store.missions(DEPLOYMENT_ID).unwrap().into_iter().map(|mission| mission.status).collect();
    assert_eq!(statuses, [MissionStatus::HandedOff, MissionStatus::Waiting]);
}

pub fn a_worktree_is_kept_and_marked_removed(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_mission(&test_mission_id(1), DEPLOYMENT_ID, "One", "/m/1.md").unwrap();
    let worktree = Worktree { path: "/wt/1".into(), branch: "mission/1".into(), base: "main".into(), base_commit: "abc123".into(), is_removed: false };
    assert!(store.worktree(&test_mission_id(1)).unwrap().is_none());
    store.add_worktree(&test_mission_id(1), &worktree).unwrap();
    assert_eq!(store.worktree(&test_mission_id(1)).unwrap(), Some(worktree.clone()));
    store.mark_worktree_removed(&test_mission_id(1)).unwrap();
    assert_eq!(store.worktree(&test_mission_id(1)).unwrap(), Some(Worktree { is_removed: true, ..worktree }));
}

pub fn a_running_session_is_kept_until_it_ends(store: &dyn Store) {
    let store = with_deployment(store);
    store.record_running_session(&running("builder-2", "a")).unwrap();
    store.record_running_session(&running("planner", "b")).unwrap();
    assert_eq!(store.running_sessions(DEPLOYMENT_ID).unwrap(), [running("builder-2", "a"), running("planner", "b")]);
    store.forget_running_session("a").unwrap();
    assert_eq!(store.running_sessions(DEPLOYMENT_ID).unwrap(), [running("planner", "b")]);
    store.forget_running_sessions(DEPLOYMENT_ID).unwrap();
    assert!(store.running_sessions(DEPLOYMENT_ID).unwrap().is_empty());
}

pub fn a_new_session_in_a_position_replaces_the_old_one(store: &dyn Store) {
    let store = with_deployment(store);
    store.record_running_session(&running("builder", "old")).unwrap();
    store.record_running_session(&running("builder", "new")).unwrap();
    // The old session's end comes later and must not forget the new one.
    store.forget_running_session("old").unwrap();
    assert_eq!(store.running_sessions(DEPLOYMENT_ID).unwrap(), [running("builder", "new")]);
}

pub fn recent_entries_of_a_kind_come_from_every_deployment(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_deployment(&deployment("s", 2)).unwrap();
    let postmortem = |text: &str| NewEntry { kind: EntryKind::Postmortem, ..note(text) };
    store.add_entry(DEPLOYMENT_ID, "commander", &postmortem("one")).unwrap();
    store.add_entry("s", "strategist", &postmortem("two")).unwrap();
    store.add_entry("s", "builder", &note("not a postmortem")).unwrap();
    store.add_entry("s", "commander", &postmortem("three")).unwrap();
    assert_eq!(texts_of(store.recent_entries_of_kind(EntryKind::Postmortem, 2).unwrap()), ["two", "three"]);
}

/// An action from the admin adding a mission titled `title`, as the record keeps it.
fn added_mission(deployment_id: &str, title: &str) -> Envelope {
    let action = Action::MissionAdd { title: title.into(), body: format!("{title}'s body") };
    Envelope::new(Actor::from_caller(None, Via::Cli), Subject::in_deployment(deployment_id), Body::Action(action))
}

fn record_of(store: &dyn Store) -> Vec<RecordedEnvelope> {
    store.envelopes_after(RECORD_START, RECORD_READ_LIMIT).unwrap()
}

fn sequences_of(recorded: &[RecordedEnvelope]) -> Vec<i64> {
    recorded.iter().map(|kept| kept.sequence).collect()
}

fn ids_recorded(recorded: &[RecordedEnvelope]) -> Vec<String> {
    recorded.iter().map(|kept| kept.envelope.id.to_string()).collect()
}

fn as_json(envelope: &Envelope) -> serde_json::Value {
    serde_json::to_value(envelope).unwrap()
}

fn is_counting_up(sequences: &[i64]) -> bool {
    sequences.windows(2).all(|pair| pair[0] < pair[1])
}

pub fn the_record_comes_back_in_the_order_it_was_written(store: &dyn Store) {
    let store = with_deployment(store);
    let minted_first = added_mission(DEPLOYMENT_ID, "minted first");
    let minted_second = added_mission(DEPLOYMENT_ID, "minted second");
    store.append_envelope(Some(DEPLOYMENT_ID), &minted_second).unwrap();
    store.append_envelope(Some(DEPLOYMENT_ID), &minted_first).unwrap();
    store.append_envelope(None, &added_mission(DEPLOYMENT_ID, "about no deployment")).unwrap();
    let recorded = record_of(store);
    assert_eq!(ids_recorded(&recorded)[..2], [minted_second.id.to_string(), minted_first.id.to_string()], "written order, not ID order");
    assert_eq!(recorded.len(), 3);
    assert!(is_counting_up(&sequences_of(&recorded)));
}

pub fn the_record_is_read_on_from_a_place(store: &dyn Store) {
    let store = with_deployment(store);
    let titles = ["one", "two", "three"];
    titles.iter().for_each(|title| store.append_envelope(Some(DEPLOYMENT_ID), &added_mission(DEPLOYMENT_ID, title)).unwrap());
    let whole = record_of(store);
    let after_first = store.envelopes_after(whole[0].sequence, 1).unwrap();
    assert_eq!(ids_recorded(&after_first), ids_recorded(&whole[1..2]), "only the next one, within the limit");
    assert!(store.envelopes_after(whole[2].sequence, RECORD_READ_LIMIT).unwrap().is_empty(), "nothing after the last");
}

pub fn a_recorded_envelope_is_found_whole_by_its_id(store: &dyn Store) {
    let store = with_deployment(store);
    let caused = Envelope { cause: Some(added_mission(DEPLOYMENT_ID, "cause").id), ..added_mission(DEPLOYMENT_ID, "kept whole") };
    store.append_envelope(Some(DEPLOYMENT_ID), &caused).unwrap();
    let found = store.envelope(caused.id).unwrap().unwrap();
    assert_eq!(as_json(&found.envelope), as_json(&caused));
    assert_eq!(found.sequence, record_of(store)[0].sequence);
    assert!(store.envelope(added_mission(DEPLOYMENT_ID, "never written").id).unwrap().is_none());
}

pub fn a_repeated_envelope_is_recorded_once(store: &dyn Store) {
    let store = with_deployment(store);
    let envelope = added_mission(DEPLOYMENT_ID, "once");
    store.append_envelope(Some(DEPLOYMENT_ID), &envelope).unwrap();
    store.append_envelope(Some(DEPLOYMENT_ID), &envelope).unwrap();
    assert_eq!(record_of(store).len(), 1);
}

pub fn deleting_a_deployment_deletes_its_record(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_deployment(&deployment("o", 2)).unwrap();
    store.append_envelope(Some(DEPLOYMENT_ID), &added_mission(DEPLOYMENT_ID, "gone")).unwrap();
    let others = added_mission("o", "kept");
    let about_none = added_mission("o", "kept too");
    store.append_envelope(Some("o"), &others).unwrap();
    store.append_envelope(None, &about_none).unwrap();
    store.close_deployment(DEPLOYMENT_ID, 5).unwrap();
    store.delete_deployment(DEPLOYMENT_ID).unwrap();
    assert_eq!(ids_recorded(&record_of(store)), [others.id.to_string(), about_none.id.to_string()]);
}

pub fn the_record_is_counted_by_day_and_forgotten_from_its_start(store: &dyn Store) {
    let store = with_deployment(store);
    let written: Vec<Envelope> = ["one", "two", "three"].iter().map(|title| added_mission(DEPLOYMENT_ID, title)).collect();
    written.iter().for_each(|envelope| store.append_envelope(Some(DEPLOYMENT_ID), envelope).unwrap());
    let whole = record_of(store);
    let days = store.record_days().unwrap();
    let written_bytes: usize = written.iter().map(|envelope| as_json(envelope).to_string().len()).sum();
    assert_eq!(days.len(), 1, "all written today: {days:?}");
    assert_eq!((days[0].day, days[0].last_sequence), (day_of(now_ms()), whole[2].sequence));
    assert!(days[0].byte_count >= written_bytes as i64, "{} < {written_bytes}", days[0].byte_count);

    store.forget_envelopes_through(whole[1].sequence).unwrap();
    assert_eq!(ids_recorded(&record_of(store)), ids_recorded(&whole[2..]));
    store.forget_envelopes_through(whole[2].sequence).unwrap();
    assert!(store.record_days().unwrap().is_empty());
    store.append_envelope(Some(DEPLOYMENT_ID), &added_mission(DEPLOYMENT_ID, "after")).unwrap();
    assert!(record_of(store)[0].sequence > whole[2].sequence, "a forgotten place is never used again");
}

pub fn a_readers_place_is_kept_and_replaced(store: &dyn Store) {
    let store = with_deployment(store);
    let place = |reader: &str, sequence: i64| ReaderPlace { reader: reader.into(), sequence, has_fallen_behind: false };
    assert!(store.reader_places().unwrap().is_empty());
    store.save_reader_place(&place("tcp", 3)).unwrap();
    store.save_reader_place(&place("supabase", 1)).unwrap();
    store.save_reader_place(&ReaderPlace { has_fallen_behind: true, ..place("tcp", 9) }).unwrap();
    assert_eq!(store.reader_places().unwrap(), [place("supabase", 1), ReaderPlace { has_fallen_behind: true, ..place("tcp", 9) }]);
}

/// For an adapter's own test, since only it knows how to open its store
/// again: what was recorded, and each reader's place, outlast the store.
pub fn the_record_is_read_on_after_a_reopen(store: &dyn Store, reopen: impl Fn() -> Box<dyn Store>) {
    let store = with_deployment(store);
    let first = added_mission(DEPLOYMENT_ID, "before");
    store.append_envelope(Some(DEPLOYMENT_ID), &first).unwrap();
    let place = ReaderPlace { reader: "tcp".into(), sequence: record_of(store)[0].sequence, has_fallen_behind: false };
    store.save_reader_place(&place).unwrap();
    let reopened = reopen();
    let second = added_mission(DEPLOYMENT_ID, "after");
    reopened.append_envelope(Some(DEPLOYMENT_ID), &second).unwrap();
    let saved_place = reopened.reader_places().unwrap();
    assert_eq!(saved_place, [place.clone()]);
    assert_eq!(ids_recorded(&reopened.envelopes_after(place.sequence, RECORD_READ_LIMIT).unwrap()), [second.id.to_string()]);
}

fn handoff_decision(choice: &str) -> Decision {
    let decided_by = Decider { position: "builder".into(), operator: "builder".into(), harness: Some("claude".into()), model: Some("opus".into()) };
    let options = vec![
        DecisionOption { condition: "the work is committed".into(), next: "reviewer".into() },
        DecisionOption { condition: "the plan is wrong".into(), next: "planner".into() },
    ];
    let situation = HandoffSituation { pipeline: "feature".into(), mission_title: "Add a hello file".into(), round: 1, seconds_on_step: Some(720) };
    Decision { kind: DecisionKind::Handoff, decided_by, options, choice: choice.into(), situation, text: "built and committed".into() }
}

fn decision_on(deployment_id: &str, mission: u32, choice: &str) -> DecisionRecord {
    DecisionRecord { id: new_envelope_id(), at_ms: now_ms(), deployment: deployment_id.into(), mission: Some(test_mission_id(mission)), decision: handoff_decision(choice), judgment: None, judged_at_ms: None }
}

pub fn a_decision_is_kept_whole_and_open(store: &dyn Store) {
    let store = with_deployment(store);
    let made = decision_on(DEPLOYMENT_ID, 1, "reviewer");
    store.add_decision(&made).unwrap();
    assert_eq!(store.decisions(DEPLOYMENT_ID, None).unwrap(), [made]);
}

pub fn a_decision_is_judged_and_judged_again(store: &dyn Store) {
    let store = with_deployment(store);
    let made = decision_on(DEPLOYMENT_ID, 1, "reviewer");
    store.add_decision(&made).unwrap();
    store.judge_decision(made.id, &Judgment::new(JudgmentReason::PassedOn, Ulid::new()), 10).unwrap();
    let sent_back = Judgment::new(JudgmentReason::SentBack, Ulid::new());
    store.judge_decision(made.id, &sent_back, 20).unwrap();
    let judged = store.decisions(DEPLOYMENT_ID, None).unwrap().remove(0);
    assert_eq!((judged.judgment, judged.judged_at_ms), (Some(sent_back), Some(20)));
    assert_eq!(judged.judgment.map(|judgment| judgment.outcome), Some(DecisionOutcome::Overturned));
}

pub fn decisions_are_found_by_mission(store: &dyn Store) {
    let store = with_deployment(store);
    let first = decision_on(DEPLOYMENT_ID, 1, "reviewer");
    let other = decision_on(DEPLOYMENT_ID, 2, "planner");
    let second = decision_on(DEPLOYMENT_ID, 1, "planner");
    [&first, &other, &second].iter().for_each(|made| store.add_decision(made).unwrap());
    assert_eq!(store.decisions(DEPLOYMENT_ID, Some(&test_mission_id(1))).unwrap(), [first.clone(), second.clone()]);
    assert_eq!(store.decisions(DEPLOYMENT_ID, None).unwrap(), [first, other, second]);
}

pub fn a_repeated_decision_is_kept_once(store: &dyn Store) {
    let store = with_deployment(store);
    let made = decision_on(DEPLOYMENT_ID, 1, "reviewer");
    store.add_decision(&made).unwrap();
    store.add_decision(&made).unwrap();
    assert_eq!(store.decisions(DEPLOYMENT_ID, None).unwrap().len(), 1);
}

pub fn judging_an_unknown_decision_fails(store: &dyn Store) {
    let store = with_deployment(store);
    assert!(store.judge_decision(Ulid::new(), &Judgment::new(JudgmentReason::PassedOn, Ulid::new()), 1).is_err());
}

pub fn deleting_a_deployment_deletes_its_decisions(store: &dyn Store) {
    let store = with_deployment(store);
    store.add_deployment(&deployment("o", 2)).unwrap();
    store.add_decision(&decision_on(DEPLOYMENT_ID, 1, "reviewer")).unwrap();
    let kept = decision_on("o", 1, "reviewer");
    store.add_decision(&kept).unwrap();
    store.close_deployment(DEPLOYMENT_ID, 5).unwrap();
    store.delete_deployment(DEPLOYMENT_ID).unwrap();
    assert!(store.decisions(DEPLOYMENT_ID, None).unwrap().is_empty());
    assert_eq!(store.decisions("o", None).unwrap(), [kept]);
}
