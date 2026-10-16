//! legiond's one address: a Unix socket only this machine can reach.
//! Clients send action envelopes over its WebSocket and get results and
//! events back; the add-on in each session uses two plain routes.

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path as UrlPath, State,
    },
    http::{header::CONNECTION, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use legion_proto::{Action, ActionResult, Activity, Body, Envelope, Outcome, Subject, Via, NAME};
use serde::Deserialize;
use tokio::sync::broadcast;
use tower_http::{set_header::SetResponseHeaderLayer, timeout::RequestBodyTimeoutLayer};
use ulid::Ulid;

use crate::{
    constants::{IDLE_CONNECTION_LIMIT, ADDON_INBOX_ROUTE, ADDON_STATE_ROUTE, WEBSOCKET_ROUTE},
    daemon::{ActivityReport, Daemon},
    listener_actors::{actor_on, Listener},
};

/// Clears a socket file left by a legiond that died, but refuses if
/// another one is still listening on it.
pub fn claim_socket(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let is_another_listening = std::os::unix::net::UnixStream::connect(path).is_ok();
    if is_another_listening {
        return Err(format!("another {NAME}d is running ({})", path.display()));
    }
    std::fs::remove_file(path).map_err(|error| format!("can't remove {}: {error}", path.display()))
}

pub fn router(daemon: Arc<Daemon>) -> Router {
    let addon_routes = Router::new().route(ADDON_STATE_ROUTE, post(receive_addon_report)).route(ADDON_INBOX_ROUTE, get(hand_out_deliveries));
    Router::new().route(WEBSOCKET_ROUTE, get(upgrade_socket_websocket)).merge(closing_after_each_answer(addon_routes, IDLE_CONNECTION_LIMIT)).with_state(daemon)
}

/// Claude Code keeps the add-on's connections open for reuse and never
/// closes them, about nine per session, which ran legiond out of open files.
/// A body that stalls is given up on too, since the idle limit only watches
/// for a request's headers.
pub fn closing_after_each_answer<S: Clone + Send + Sync + 'static>(routes: Router<S>, body_stall_limit: Duration) -> Router<S> {
    routes
        .layer(RequestBodyTimeoutLayer::new(body_stall_limit))
        .layer(SetResponseHeaderLayer::overriding(CONNECTION, HeaderValue::from_static("close")))
}

/// What the add-on posts. `addon` and `model` come once, when it connects;
/// `context` (how full the conversation is, in percent) once it's known.
#[derive(Deserialize)]
struct AddonReport {
    state: Activity,
    detail: Option<String>,
    addon: Option<String>,
    model: Option<String>,
    context: Option<u8>,
    /// What the session wrote at the end of its turn.
    answer: Option<String>,
}

async fn receive_addon_report(State(daemon): State<Arc<Daemon>>, UrlPath(session_id): UrlPath<String>, Json(report): Json<AddonReport>) -> StatusCode {
    let activity_report = ActivityReport { activity: report.state, detail: report.detail, addon_version: report.addon, model: report.model, context_percent: report.context, final_answer: report.answer };
    // Taking a report writes to the store, which blocks.
    let reported = tokio::task::spawn_blocking(move || daemon.report_session(&session_id, activity_report, Via::Addon)).await;
    match reported.map_err(|error| error.to_string()).and_then(|taken| taken) {
        Ok(true) => StatusCode::NO_CONTENT,
        Ok(false) => StatusCode::NOT_FOUND,
        Err(error) => {
            eprintln!("{NAME}d: {error}");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

async fn hand_out_deliveries(State(daemon): State<Arc<Daemon>>, UrlPath(session_id): UrlPath<String>) -> Response {
    match daemon.take_deliveries(&session_id) {
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Ok(Some(messages)) if messages.is_empty() => StatusCode::NO_CONTENT.into_response(),
        Ok(Some(messages)) => Json(serde_json::json!({ "messages": messages })).into_response(),
    }
}

pub async fn upgrade_socket_websocket(State(daemon): State<Arc<Daemon>>, websocket: WebSocketUpgrade) -> Response {
    websocket.on_upgrade(move |socket| serve_client(daemon, socket, Listener::Socket))
}

pub async fn upgrade_web_websocket(State(daemon): State<Arc<Daemon>>, websocket: WebSocketUpgrade) -> Response {
    websocket.on_upgrade(move |socket| serve_client(daemon, socket, Listener::Web))
}

async fn send_envelope(socket: &mut WebSocket, envelope: &Envelope) -> Result<(), String> {
    let text = serde_json::to_string(envelope).map_err(|error| error.to_string())?;
    socket.send(Message::Text(text.into())).await.map_err(|error| error.to_string())
}

/// An error result for text that isn't an envelope legiond can take, tied to
/// the action's ID and name when the text has them.
fn refuse_unreadable(daemon: &Daemon, text: &str, problem: String) -> Envelope {
    let raw: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let reply_to = raw.get("id").and_then(serde_json::Value::as_str).and_then(|id| Ulid::from_string(id).ok());
    let name = raw.get("name").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    daemon.result_of(name, reply_to, Subject::default(), Err(problem))
}

/// The action in `text`, its actor as this listener lets it say, or the
/// result refusing it.
fn read_action(daemon: &Daemon, listener: Listener, text: &str) -> Result<Envelope, Envelope> {
    let envelope = serde_json::from_str::<Envelope>(text).map_err(|error| refuse_unreadable(daemon, text, format!("can't read the envelope: {error}")))?;
    match actor_on(listener, envelope.actor.clone(), daemon.events.machine()) {
        Ok(actor) => Ok(Envelope { actor, ..envelope }),
        Err(problem) => Err(daemon.result_of(envelope.body.name(), Some(envelope.id), envelope.subject, Err(problem))),
    }
}

async fn answer(daemon: &Arc<Daemon>, listener: Listener, text: &str) -> Envelope {
    let envelope = match read_action(daemon, listener, text) {
        Ok(envelope) => envelope,
        Err(refusal) => return refusal,
    };
    let key = (envelope.actor.clone(), envelope.id);
    let is_read = matches!(&envelope.body, Body::Action(action) if action.is_read());
    let name = envelope.body.name();
    let failed = {
        let (failing_daemon, name, reply_to, subject) = (daemon.clone(), envelope.body.name(), Some(envelope.id), envelope.subject.clone());
        move |problem: String| failing_daemon.result_of(name, reply_to, subject, Err(problem))
    };
    let failed_to_run = failed.clone();
    let acting_daemon = daemon.clone();
    let work = async move {
        // Starting a session blocks briefly; keep it off the async threads.
        let acted = tokio::task::spawn_blocking(move || acting_daemon.act(envelope)).await;
        acted.unwrap_or_else(|error| failed(format!("{NAME}d failed: {error}")))
    };
    if is_read {
        return work.await;
    }
    daemon.request_replays.run_once(key, &name, work).await.unwrap_or_else(failed_to_run)
}

fn asks_to_watch(text: &str) -> bool {
    serde_json::from_str::<Envelope>(text).is_ok_and(|envelope| matches!(envelope.body, Body::Action(Action::EventsWatch {})))
}

fn is_ok(result: &Envelope) -> bool {
    matches!(&result.body, Body::Result(ActionResult { outcome: Outcome::Ok(_), .. }))
}

/// One client: a result for each action, and once it's let watch, every
/// event too. Ends when the client goes away.
async fn serve_client(daemon: Arc<Daemon>, mut socket: WebSocket, listener: Listener) {
    let mut watched_events: Option<broadcast::Receiver<Envelope>> = None;
    loop {
        let next_event = async {
            match watched_events.as_mut() {
                Some(receiver) => receiver.recv().await.ok(),
                None => std::future::pending().await,
            }
        };
        let sent = tokio::select! {
            incoming = socket.recv() => {
                let Some(Ok(Message::Text(text))) = incoming else {
                    if matches!(incoming, Some(Ok(_))) { continue }
                    break;
                };
                // Subscribed before the answer, so nothing that happens meanwhile is missed.
                let subscription = asks_to_watch(&text).then(|| daemon.events.subscribe());
                let result = answer(&daemon, listener, &text).await;
                let is_let_watch = subscription.is_some() && is_ok(&result);
                if is_let_watch {
                    watched_events = subscription;
                }
                send_envelope(&mut socket, &result).await
            }
            Some(event) = next_event => send_envelope(&mut socket, &event).await,
        };
        if sent.is_err() {
            break;
        }
    }
}
