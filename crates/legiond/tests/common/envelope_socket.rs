//! Talking to legiond in envelopes over a raw WebSocket, to see exactly what
//! it sends: results, events, and the actions Legion takes on its own.

use std::{path::Path, time::Duration};

use futures_util::{SinkExt, StreamExt};
use legion_proto::{Action, ActionResult, Actor, Body, Envelope, EventBody, Outcome, Reply, Subject, Via};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::UnixStream,
};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

pub const ENVELOPE_WAIT_LIMIT: Duration = Duration::from_secs(40);
const WEB_POLL_GAP: Duration = Duration::from_millis(100);

pub async fn dial(socket: &Path) -> WebSocketStream<UnixStream> {
    let stream = UnixStream::connect(socket).await.unwrap();
    tokio_tungstenite::client_async("ws://legiond/ws", stream).await.unwrap().0
}

/// legiond binds its web address a moment after its socket.
pub async fn dial_web(port: u16) -> WebSocketStream<impl AsyncRead + AsyncWrite + Unpin> {
    let started = std::time::Instant::now();
    loop {
        if let Ok((websocket, _)) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await {
            return websocket;
        }
        assert!(started.elapsed() < ENVELOPE_WAIT_LIMIT, "the web address never answered");
        tokio::time::sleep(WEB_POLL_GAP).await;
    }
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub async fn send_text<S: AsyncRead + AsyncWrite + Unpin>(websocket: &mut WebSocketStream<S>, text: String) {
    websocket.send(Message::Text(text.into())).await.unwrap();
}

pub async fn send<S: AsyncRead + AsyncWrite + Unpin>(websocket: &mut WebSocketStream<S>, envelope: &Envelope) {
    send_text(websocket, serde_json::to_string(envelope).unwrap()).await;
}

pub async fn next_envelope<S: AsyncRead + AsyncWrite + Unpin>(websocket: &mut WebSocketStream<S>) -> Envelope {
    loop {
        let Message::Text(text) = websocket.next().await.unwrap().unwrap() else { continue };
        return serde_json::from_str(&text).unwrap();
    }
}

pub async fn next_result<S: AsyncRead + AsyncWrite + Unpin>(websocket: &mut WebSocketStream<S>) -> (Envelope, ActionResult) {
    loop {
        let envelope = next_envelope(websocket).await;
        if let Body::Result(result) = envelope.body.clone() {
            return (envelope, result);
        }
    }
}

pub fn from_admin(subject: Subject, action: Action) -> Envelope {
    Envelope::new(Actor::from_caller(None, Via::Cli), subject, Body::Action(action))
}

/// A connection the admin watches events on, already let watch.
pub async fn watch(socket: &Path) -> WebSocketStream<UnixStream> {
    let mut watcher = dial(socket).await;
    send(&mut watcher, &from_admin(Subject::default(), Action::EventsWatch {})).await;
    let (_, watching) = next_result(&mut watcher).await;
    assert!(matches!(watching.outcome, Outcome::Ok(Reply::Done)), "{watching:?}");
    watcher
}

/// The first envelope that `wanted` picks, within the wait limit.
pub async fn first_envelope<S: AsyncRead + AsyncWrite + Unpin>(websocket: &mut WebSocketStream<S>, wanted: impl Fn(&Envelope) -> bool) -> Envelope {
    let found = async {
        loop {
            let envelope = next_envelope(websocket).await;
            if wanted(&envelope) {
                return envelope;
            }
        }
    };
    tokio::time::timeout(ENVELOPE_WAIT_LIMIT, found).await.expect("the envelope never came")
}

/// The action `wanted` picks, and the `entry.added` event it led to. Watchers
/// hear of an action once it has gone through, so its entry may come first.
pub async fn action_and_its_entry<S: AsyncRead + AsyncWrite + Unpin>(websocket: &mut WebSocketStream<S>, wanted: impl Fn(&Envelope) -> bool) -> (Envelope, Envelope) {
    let found = async {
        let mut seen_before = Vec::new();
        let action = loop {
            let envelope = next_envelope(websocket).await;
            if wanted(&envelope) {
                break envelope;
            }
            seen_before.push(envelope);
        };
        let added_before = seen_before.into_iter().find(|envelope| is_entry_added_by(envelope, action.id));
        let added = match added_before {
            Some(added) => added,
            None => loop {
                let envelope = next_envelope(websocket).await;
                if is_entry_added_by(&envelope, action.id) {
                    break envelope;
                }
            },
        };
        (action, added)
    };
    tokio::time::timeout(ENVELOPE_WAIT_LIMIT, found).await.expect("the action or its entry never came")
}

/// An `entry.post` action Legion took on its own whose text has `text_part`.
pub fn is_legion_post_with(envelope: &Envelope, text_part: &str) -> bool {
    let is_legions = envelope.actor.kind == legion_proto::ActorKind::Legion;
    matches!(&envelope.body, Body::Action(Action::EntryPost { text, .. }) if is_legions && text.contains(text_part))
}

/// The `entry.added` event that `cause` led to.
pub fn is_entry_added_by(envelope: &Envelope, cause: ulid::Ulid) -> bool {
    matches!(envelope.body, Body::Event(EventBody::EntryAdded { .. })) && envelope.cause == Some(cause)
}
