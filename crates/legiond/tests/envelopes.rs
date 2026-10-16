//! legiond takes action envelopes and answers with result envelopes tied to
//! them; watchers get events as envelopes. The web address always acts as
//! the admin from the web, and a control adapter's work comes through the
//! same door.

mod common;

use std::time::Duration;

use common::{
    envelope_socket::{action_and_its_entry, dial, dial_web, free_port, from_admin, next_envelope, next_result, send, send_text, watch},
    ThrowawayLegion, OPERATOR,
};
use legion_proto::{Action, ActionResult, Actor, ActorKind, Body, Caller, Entry, EntryKind, Envelope, EventBody, NewEntry, Outcome, Reply, Subject, Via};
use serde_json::json;

const WAIT_LIMIT: Duration = Duration::from_secs(20);
/// Long enough for an event to arrive if one were going to.
const QUIET_WAIT: Duration = Duration::from_secs(2);
const DROPPED_TITLE: &str = "Dropped in the inbox";
const INBOX_FOLDER_NAME: &str = "inbox";

fn error_of(result: &ActionResult) -> &str {
    match &result.outcome {
        Outcome::Error(error) => error,
        Outcome::Ok(reply) => panic!("expected an error, got {reply:?}"),
    }
}


fn in_deployment(deployment: &str) -> Subject {
    Subject { deployment: Some(deployment.into()), ..Subject::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_raw_action_gets_a_result_tied_to_it_from_legion() {
    let legion = ThrowawayLegion::start("raw-action").await;
    let mut socket = dial(&legion.socket).await;
    let ping = from_admin(Subject::default(), Action::LegionPing {});
    send(&mut socket, &ping).await;
    let (envelope, result) = next_result(&mut socket).await;
    assert_eq!(result.reply_to, Some(ping.id));
    assert_eq!(result.name, "legion.ping");
    assert!(matches!(result.outcome, Outcome::Ok(Reply::Pong { .. })), "{result:?}");
    assert_eq!(envelope.actor.kind, ActorKind::Legion);
    assert!(envelope.actor.machine.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_isnt_an_action_legiond_takes_gets_an_error_naming_it() {
    let legion = ThrowawayLegion::start("not-actions").await;
    let mut socket = dial(&legion.socket).await;

    let event = Envelope::new(Actor::from_caller(None, Via::Cli), Subject::default(), Body::Event(EventBody::SetupChanged {}));
    send(&mut socket, &event).await;
    let (_, refused_event) = next_result(&mut socket).await;
    assert_eq!(error_of(&refused_event), "legiond takes actions, not events");
    assert_eq!(refused_event.reply_to, Some(event.id));

    let ping = from_admin(Subject::default(), Action::LegionPing {});
    let unknown = serde_json::to_string(&ping).unwrap().replace("legion.ping", "mission.explode");
    send_text(&mut socket, unknown).await;
    let (_, refused_name) = next_result(&mut socket).await;
    assert!(error_of(&refused_name).contains("mission.explode"), "{refused_name:?}");
    assert_eq!((refused_name.reply_to, refused_name.name.as_str()), (Some(ping.id), "mission.explode"));

    let claims_web = Envelope::new(Actor::from_caller(None, Via::Web), Subject::default(), Body::Action(Action::LegionPing {}));
    send(&mut socket, &claims_web).await;
    let (_, refused_via) = next_result(&mut socket).await;
    assert!(error_of(&refused_via).contains("not web"), "{refused_via:?}");

    let unbuilt = from_admin(Subject::default(), Action::HooksStatus {});
    send(&mut socket, &unbuilt).await;
    let (_, refused_unbuilt) = next_result(&mut socket).await;
    assert_eq!(error_of(&refused_unbuilt), "legiond doesn't take hooks.status yet");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_web_address_acts_as_the_admin_from_the_web_whatever_the_envelope_says() {
    let port = free_port();
    let mut legion = ThrowawayLegion::start_with_settings("web-via", &json!({ "webPort": port })).await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    // Only the admin adds missions, so a session that claims it's the command line shows which one it was taken as.
    let claimed = Actor::from_caller(Some(Caller { deployment: deployment.clone(), position: OPERATOR.into() }), Via::Cli);
    let add = |title: &str| Envelope::new(claimed.clone(), in_deployment(&deployment), Body::Action(Action::MissionAdd { title: title.into(), body: "Say echo.".into() }));

    let mut socket = dial(&legion.socket).await;
    send(&mut socket, &add("on the socket")).await;
    let (_, on_the_socket) = next_result(&mut socket).await;
    assert!(error_of(&on_the_socket).contains("only the admin creates missions"), "{on_the_socket:?}");

    let mut web = dial_web(port).await;
    send(&mut web, &add("on the web")).await;
    let (_, on_the_web) = next_result(&mut web).await;
    assert!(matches!(on_the_web.outcome, Outcome::Ok(Reply::Missions { .. })), "{on_the_web:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watcher_gets_each_new_entry_as_an_entry_added_envelope() {
    let mut legion = ThrowawayLegion::start("watch-envelopes").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let mut watcher = dial(&legion.socket).await;
    send(&mut watcher, &from_admin(Subject::default(), Action::EventsWatch {})).await;
    let (_, watching) = next_result(&mut watcher).await;
    assert!(matches!(watching.outcome, Outcome::Ok(Reply::Done)), "{watching:?}");

    let note = NewEntry { kind: EntryKind::Note, mission: None, to: None, text: "watched".into(), answers: None };
    legion.post(&deployment, note).await;
    let added = tokio::time::timeout(WAIT_LIMIT, async {
        loop {
            let envelope = next_envelope(&mut watcher).await;
            if let Body::Event(EventBody::EntryAdded { entry: Entry { ref text, .. } }) = envelope.body {
                if text == "watched" {
                    return envelope;
                }
            }
        }
    })
    .await
    .expect("no entry.added for the note");
    assert_eq!(added.body.name(), "entry.added");
    assert_eq!(added.subject.deployment, Some(deployment));
    assert_eq!(added.actor.kind, ActorKind::Legion);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_isnt_let_watch() {
    let mut legion = ThrowawayLegion::start("session-watch").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let mut session = dial(&legion.socket).await;
    let as_session = Actor::from_caller(Some(Caller { deployment: deployment.clone(), position: OPERATOR.into() }), Via::Mcp);
    send(&mut session, &Envelope::new(as_session, Subject::default(), Body::Action(Action::EventsWatch {}))).await;
    let (_, refused) = next_result(&mut session).await;
    assert!(error_of(&refused).contains("watch everything"), "{refused:?}");

    let note = NewEntry { kind: EntryKind::Note, mission: None, to: None, text: "not for the session".into(), answers: None };
    legion.post(&deployment, note).await;
    let anything_more = tokio::time::timeout(QUIET_WAIT, next_envelope(&mut session)).await;
    assert!(anything_more.is_err(), "a refused watcher got {anything_more:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mission_dropped_in_a_folder_comes_in_through_the_door() {
    let mut legion = ThrowawayLegion::start("dropped-mission").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let settings_file = legion.setup_file("legion.json");
    let mut settings: serde_json::Value = std::fs::read_to_string(&settings_file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_else(|| json!({}));
    settings["controls"] = json!([{ "adapter": "folder", "deployment": deployment, "path": INBOX_FOLDER_NAME }]);
    std::fs::write(&settings_file, settings.to_string()).unwrap();
    let inbox = legion.repo.join(INBOX_FOLDER_NAME);
    std::fs::create_dir_all(&inbox).unwrap();
    let mut watcher = watch(&legion.socket).await;
    std::fs::write(inbox.join("new.md"), format!("# {DROPPED_TITLE}\nSay echo.")).unwrap();

    let (add, added) = action_and_its_entry(&mut watcher, |envelope| matches!(&envelope.body, Body::Action(Action::MissionAdd { title, .. }) if title == DROPPED_TITLE)).await;
    assert_eq!((add.actor.kind, add.actor.via.clone()), (ActorKind::Admin, Some(Via::Control("folder".into()))));
    assert!(matches!(&added.body, Body::Event(EventBody::EntryAdded { entry }) if entry.kind == EntryKind::MissionAdded && entry.text == DROPPED_TITLE), "the mission was added through the door: {added:?}");
    // Filed away just after it's added.
    common::wait_for(|| inbox.join("taken/new.md").exists().then_some(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watcher_hears_of_an_action_only_once_it_has_gone_through() {
    let mut legion = ThrowawayLegion::start("watch-actions").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let mut watcher = watch(&legion.socket).await;
    let mut asker = dial(&legion.socket).await;
    let refused = from_admin(in_deployment(&deployment).on_mission("NOSUCH"), Action::MissionFinish {});
    let read = from_admin(in_deployment(&deployment), Action::MissionList {});
    let went_through = from_admin(in_deployment(&deployment), Action::EntryPost { kind: EntryKind::Note, to: None, text: "heard".into(), answers: None });
    for action in [&refused, &read, &went_through] {
        send(&mut asker, action).await;
        next_result(&mut asker).await;
    }

    let actions_heard = tokio::time::timeout(QUIET_WAIT, async {
        let mut heard = Vec::new();
        loop {
            let envelope = next_envelope(&mut watcher).await;
            if matches!(envelope.body, Body::Action(_)) {
                heard.push(envelope.id);
            }
            if heard.contains(&went_through.id) {
                return heard;
            }
        }
    })
    .await
    .expect("the action that went through was never heard of");
    assert_eq!(actions_heard, [went_through.id], "neither the refused action nor the read");
}
