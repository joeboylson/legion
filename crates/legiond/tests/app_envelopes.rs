//! The envelopes the browser app sends, exactly as app/src/lib/envelopes.ts
//! writes them, work through the web address: it shows a folder, starts a
//! deployment, adds a mission, sees the log change live and answers a question.

mod common;

use common::{
    envelope_socket::{dial_web, first_envelope, free_port, next_result, send_text},
    ThrowawayLegion, PIPELINE,
};
use legion_proto::{ActionResult, Body, EntryKind, EventBody, NewEntry, Outcome, Reply, COMMANDER, HUMAN};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use ulid::Ulid;

const TITLE: &str = "From the browser";
const QUESTION: &str = "Which colour?";
const ANSWER: &str = "Blue.";

/// What the app's `actionEnvelope` makes: every subject field there, null where unused.
fn app_envelope(name: &str, data: Value, about: Value) -> String {
    let mut subject = json!({ "folder": null, "deployment": null, "mission": null, "part": null, "position": null });
    about.as_object().into_iter().flatten().for_each(|(field, value)| subject[field] = value.clone());
    let actor = json!({ "kind": "admin", "machine": null, "deployment": null, "position": null, "via": "web" });
    json!({ "v": 1, "id": Ulid::new().to_string(), "at": 0, "actor": actor, "subject": subject, "cause": null, "type": "action", "name": name, "data": data }).to_string()
}

async fn ask<S: AsyncRead + AsyncWrite + Unpin>(web: &mut WebSocketStream<S>, name: &str, data: Value, about: Value) -> Reply {
    send_text(web, app_envelope(name, data, about)).await;
    let (_, ActionResult { outcome, .. }) = next_result(web).await;
    match outcome {
        Outcome::Ok(reply) => reply,
        Outcome::Error(error) => panic!("{name} failed: {error}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_apps_envelopes_work_through_the_web_address() {
    let port = free_port();
    let mut legion = ThrowawayLegion::start_with_settings("app-envelopes", &json!({ "webPort": port })).await;
    legion.set_up_folder().await;
    let mut watcher = dial_web(port).await;
    assert!(matches!(ask(&mut watcher, "events.watch", json!({}), json!({})).await, Reply::Done));
    let mut web = dial_web(port).await;

    let Reply::FolderDetail { detail } = ask(&mut web, "folder.read", json!({}), json!({ "folder": legion.folder() })).await else { panic!("no folder") };
    assert!(detail.pipelines.iter().any(|pipeline| pipeline.name == PIPELINE));
    let Reply::Deployment { deployment } = ask(&mut web, "deployment.start", json!({ "pipeline": PIPELINE, "name": null }), json!({ "folder": legion.folder() })).await else {
        panic!("no deployment")
    };
    let Reply::Missions { missions } = ask(&mut web, "mission.add", json!({ "title": TITLE, "body": "Say echo." }), json!({ "deployment": deployment.id })).await else { panic!("no missions") };
    assert_eq!(missions[0].title, TITLE);
    first_envelope(&mut watcher, |envelope| matches!(&envelope.body, Body::Event(EventBody::EntryAdded { entry }) if entry.text == TITLE)).await;

    let mut commander = legion.client_as(&deployment.id, COMMANDER);
    let question = NewEntry { kind: EntryKind::Question, mission: None, to: None, text: QUESTION.into(), answers: None };
    let (ask_question, about) = common::entry_post(&deployment.id, question);
    let Ok(Reply::Entry { entry: asked }) = commander.ask_action(ask_question, about).await else { panic!("no question") };
    let answer = json!({ "kind": "answer", "to": null, "text": ANSWER, "answers": asked.id });
    let Reply::Entry { entry: answered } = ask(&mut web, "entry.post", answer, json!({ "deployment": deployment.id })).await else { panic!("no answer") };
    assert_eq!((answered.kind, answered.to.as_deref(), answered.from.as_str()), (EntryKind::Answer, Some(COMMANDER), HUMAN));

    let Reply::Entries { entries } = ask(&mut web, "log.read", json!({ "filter": { "mission": null, "position": null, "kinds": null, "since_ms": null, "open_questions": false } }), json!({ "deployment": deployment.id })).await else {
        panic!("no log")
    };
    assert!(entries.iter().any(|entry| entry.text == ANSWER));
}
