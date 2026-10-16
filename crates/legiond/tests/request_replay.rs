//! An action runs once, even when its connection drops mid-run and the
//! caller sends the same envelope again on a fresh one.

mod common;

use std::path::Path;

use common::ThrowawayLegion;
use futures_util::{SinkExt, StreamExt};
use legion_proto::{Action, ActionResult, Actor, Body, Envelope, Outcome, Reply, Subject, Via};
use tokio::net::UnixStream;
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

async fn dial(socket: &Path) -> WebSocketStream<UnixStream> {
    let stream = UnixStream::connect(socket).await.unwrap();
    tokio_tungstenite::client_async("ws://legiond/ws", stream).await.unwrap().0
}

async fn send(websocket: &mut WebSocketStream<UnixStream>, envelope: &Envelope) {
    websocket.send(Message::Text(serde_json::to_string(envelope).unwrap().into())).await.unwrap();
}

async fn result_of(websocket: &mut WebSocketStream<UnixStream>) -> ActionResult {
    loop {
        let Message::Text(text) = websocket.next().await.unwrap().unwrap() else { continue };
        let Body::Result(result) = serde_json::from_str::<Envelope>(&text).unwrap().body else { continue };
        return result;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_id_adds_one_mission_and_gets_the_same_result() {
    let mut legion = ThrowawayLegion::start("replay").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    let subject = Subject { deployment: Some(deployment.clone()), ..Subject::default() };
    let add = Envelope::new(Actor::from_caller(None, Via::Cli), subject, Body::Action(Action::MissionAdd { title: "once".into(), body: "Say echo.".into() }));

    let mut dropped = dial(&legion.socket).await;
    send(&mut dropped, &add).await;
    drop(dropped);
    let mut fresh = dial(&legion.socket).await;
    send(&mut fresh, &add).await;
    let first = result_of(&mut fresh).await;
    let mut later = dial(&legion.socket).await;
    send(&mut later, &add).await;
    let second = result_of(&mut later).await;

    assert!(matches!(first.outcome, Outcome::Ok(Reply::Missions { .. })), "{first:?}");
    assert_eq!(format!("{first:?}"), format!("{second:?}"));
    assert_eq!(first.reply_to, Some(add.id));
    let Reply::Missions { missions } = legion.send(Action::MissionList {}, Subject::in_deployment(deployment.clone())).await else { panic!("no missions") };
    assert_eq!(missions.len(), 2, "the start's mission and one \"once\"");
}
