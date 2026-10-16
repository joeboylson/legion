//! The add-on's calls end their connections once answered, so Claude Code
//! can't keep them open; the WebSocket route is left alone. What they carry
//! goes through the door: a report as a `session.report` action from the
//! session, and each message the inbox hands over as an `entry.delivered`.

mod common;

use std::{path::Path, time::Duration};

use common::{
    envelope_socket::{first_envelope, next_envelope, watch},
    ThrowawayLegion,
};
use legion_proto::{Action, ActorKind, Body, Command, EntryKind, Envelope, EventBody, NewEntry, Via, COMMANDER};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

async fn answer_to(socket: &Path, request: &str) -> String {
    let mut stream = UnixStream::connect(socket).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buffer = [0u8; 2048];
    let read = stream.read(&mut buffer).await.unwrap();
    String::from_utf8_lossy(&buffer[..read]).to_lowercase()
}

#[tokio::test(flavor = "multi_thread")]
async fn addon_answers_close_the_connection_and_the_websocket_route_does_not() {
    let legion = ThrowawayLegion::start("addon-close").await;

    let report = answer_to(&legion.socket, "POST /sessions/none/state HTTP/1.1\r\nHost: legiond\r\nContent-Type: application/json\r\nContent-Length: 16\r\n\r\n{\"state\":\"idle\"}").await;
    assert!(report.starts_with("http/1.1 404"), "{report}");
    assert!(report.contains("connection: close"), "{report}");

    let inbox = answer_to(&legion.socket, "GET /sessions/none/inbox HTTP/1.1\r\nHost: legiond\r\n\r\n").await;
    assert!(inbox.starts_with("http/1.1 404"), "{inbox}");
    assert!(inbox.contains("connection: close"), "{inbox}");

    let websocket = answer_to(&legion.socket, "GET /ws HTTP/1.1\r\nHost: legiond\r\n\r\n").await;
    assert!(!websocket.contains("connection: close"), "{websocket}");
}

const KNOWN_ADDON_VERSION: &str = "1";
const MESSAGE: &str = "for the commander's inbox";
/// Long enough for a second report to have shown up if it were going to.
const QUIET_WAIT: Duration = Duration::from_secs(2);

fn is_report(envelope: &Envelope) -> bool {
    matches!(envelope.body, Body::Action(Action::SessionReport { .. }))
}

fn is_added_message(envelope: &Envelope) -> bool {
    matches!(&envelope.body, Body::Event(EventBody::EntryAdded { entry }) if entry.text == MESSAGE)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_is_the_sessions_action_and_a_delivery_names_its_entry() {
    let mut legion = ThrowawayLegion::start("addon-door").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let mut watcher = watch(&legion.socket).await;
    let commander = legion.addon_session_of(COMMANDER);
    let busy = json!({ "state": "busy", "detail": "reading", "addon": KNOWN_ADDON_VERSION });

    legion.report_addon_state(&commander, &busy).await;
    let report = first_envelope(&mut watcher, is_report).await;
    assert_eq!((report.actor.kind, report.actor.via.clone()), (ActorKind::Session, Some(Via::Addon)));
    assert_eq!((report.actor.position.as_deref(), report.subject.position.as_deref()), (Some(COMMANDER), Some(COMMANDER)));
    assert_eq!(report.subject.deployment.as_deref(), Some(deployment.as_str()));

    legion.report_addon_state(&commander, &busy).await;
    let repeated = tokio::time::timeout(QUIET_WAIT, async {
        loop {
            if is_report(&next_envelope(&mut watcher).await) {
                return;
            }
        }
    })
    .await;
    assert!(repeated.is_err(), "the same report again is no action");

    let message = NewEntry { kind: EntryKind::Message, mission: None, to: Some(COMMANDER.into()), text: MESSAGE.into(), answers: None };
    legion.send(Command::Post { deployment, entry: message }).await;
    let added = first_envelope(&mut watcher, is_added_message).await;
    let inbox = legion.take_addon_inbox(&commander).await;
    assert!(inbox.contains(MESSAGE), "{inbox}");
    let delivered = first_envelope(&mut watcher, |envelope| matches!(&envelope.body, Body::Event(EventBody::EntryDelivered { entry }) if entry.text == MESSAGE)).await;
    assert_eq!(delivered.cause, Some(added.id));
    assert_eq!(delivered.subject.position.as_deref(), Some(COMMANDER));
}
