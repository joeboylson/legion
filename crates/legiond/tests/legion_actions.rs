//! What Legion writes on its own goes through the door as an `entry.post`
//! action from Legion, and every entry added names the action behind it as
//! its cause.

mod common;

use common::{
    envelope_socket::{dial, first_envelope, from_admin, is_entry_added_by, is_legion_post_with, next_result, send, watch},
    ThrowawayLegion,
};
use legion_proto::{Action, ActorKind, Body, Entry, EntryKind, EventBody, Outcome, Subject, COMMANDER, LEGION};
use serde_json::json;

const KNOWN_ADDON_VERSION: &str = "1";

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_work_notice_is_legions_own_action_and_causes_its_entry() {
    let mut legion = ThrowawayLegion::start("stall-action").await;
    legion.set_up_folder().await;
    legion.start_deployment_with_a_mission().await;
    let mut watcher = watch(&legion.socket).await;

    let commander = legion.addon_session_of(COMMANDER);
    legion.report_addon_state(&commander, &json!({ "state": "idle", "addon": KNOWN_ADDON_VERSION })).await;

    let notice = first_envelope(&mut watcher, |envelope| is_legion_post_with(envelope, "Work waiting on you")).await;
    assert_eq!(notice.actor.via, None, "Legion's own actions come from no client");
    let added = first_envelope(&mut watcher, |envelope| is_entry_added_by(envelope, notice.id)).await;
    assert!(matches!(added.body, Body::Event(EventBody::EntryAdded { entry: Entry { kind: EntryKind::Message, ref from, .. } }) if from == LEGION));
}

#[tokio::test(flavor = "multi_thread")]
async fn restarting_a_commander_that_ended_by_itself_is_legions_own_action() {
    let mut legion = ThrowawayLegion::start("restart-action").await;
    legion.set_up_folder().await;
    legion.start_deployment_with_a_mission().await;
    let mut watcher = watch(&legion.socket).await;

    legion.end_session_by_itself(COMMANDER);

    let start = first_envelope(&mut watcher, |envelope| envelope.actor.kind == ActorKind::Legion && matches!(&envelope.body, Body::Action(Action::SessionStart { operator, .. }) if operator == COMMANDER)).await;
    let started = first_envelope(&mut watcher, |envelope| is_entry_added_by(envelope, start.id)).await;
    assert!(matches!(started.body, Body::Event(EventBody::EntryAdded { entry: Entry { kind: EntryKind::SessionStarted, .. } })), "{started:?}");
    let note = first_envelope(&mut watcher, |envelope| is_legion_post_with(envelope, "Legion started it again")).await;
    first_envelope(&mut watcher, |envelope| is_entry_added_by(envelope, note.id)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mission_the_admin_adds_is_logged_because_of_the_add() {
    let mut legion = ThrowawayLegion::start("add-cause").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let mut watcher = watch(&legion.socket).await;

    let in_deployment = Subject { deployment: Some(deployment), ..Subject::default() };
    let add = from_admin(in_deployment, Action::MissionAdd { title: "caused".into(), body: "Say echo.".into() });
    let mut asker = dial(&legion.socket).await;
    send(&mut asker, &add).await;
    let (_, result) = next_result(&mut asker).await;
    assert!(matches!(result.outcome, Outcome::Ok(_)), "{result:?}");

    let added = first_envelope(&mut watcher, |envelope| matches!(&envelope.body, Body::Event(EventBody::EntryAdded { entry }) if entry.kind == EntryKind::MissionAdded && entry.text == "caused")).await;
    assert_eq!(added.cause, Some(add.id));
}
