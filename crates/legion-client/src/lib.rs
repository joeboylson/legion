//! Talking to legiond over its WebSocket: shared by the legion command
//! and the app. Each call goes out as an action envelope and comes back as
//! its result.

use std::{path::PathBuf, time::Duration};

use futures_util::{SinkExt, StreamExt};
use legion_proto::{
    command_actions::{action_from_command, event_from_envelope},
    Action, ActionResult, Actor, Body, Caller, Command, Envelope, Outcome, Reply, ServerMessage, Subject, Via, ENV_DEPLOYMENT, ENV_POSITION, ENV_SOCKET, NAME,
};
use tokio::{net::UnixStream, time::timeout};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

/// The URL is only for the WebSocket handshake; the socket decides where it goes.
const HANDSHAKE_URL: &str = "ws://legiond/ws";

pub struct Client {
    socket_path: PathBuf,
    /// None until the first call, and again after a connection is dropped
    /// or given up on; the next call dials a fresh one.
    websocket: Option<WebSocketStream<UnixStream>>,
    /// Who its actions are from: the admin or a session, and how they're sent.
    actor: Actor,
}

/// Why one try at a call failed.
enum Failure {
    /// The connection went away: worth one more try on a fresh one.
    Dropped(String),
    /// legiond got the call and answered with an error.
    Refused(String),
}

/// Inside a session legiond started, the deployment and position it speaks for.
fn caller_from_environment() -> Option<Caller> {
    let deployment = std::env::var(ENV_DEPLOYMENT).ok()?;
    let position = std::env::var(ENV_POSITION).ok()?;
    Some(Caller { deployment, position })
}

fn socket_path_from_environment() -> Result<PathBuf, String> {
    match std::env::var_os(ENV_SOCKET) {
        Some(path) => Ok(path.into()),
        None => legion_proto::socket_path().ok_or("HOME isn't set".into()),
    }
}

fn didnt_answer(reason: &str) -> String {
    format!("Legion didn't answer: {reason}")
}

/// The result is this action's, or legiond couldn't tell which action it answers.
fn answers(result: &ActionResult, action_envelope: &Envelope) -> bool {
    result.reply_to.is_none_or(|reply_to| reply_to == action_envelope.id)
}

impl Client {
    /// A client that dials when it first has something to say, from the command line.
    pub fn at(socket_path: PathBuf) -> Client {
        Client::at_as(socket_path, caller_from_environment())
    }

    /// Like `at`, but speaking as `caller` whatever the environment says:
    /// for a process that talks to more than one legiond at once.
    pub fn at_as(socket_path: PathBuf, caller: Option<Caller>) -> Client {
        Client { socket_path, websocket: None, actor: Actor::from_caller(caller, Via::Cli) }
    }

    /// The same client, saying its actions come through `via`.
    pub fn via(self, via: Via) -> Client {
        Client { actor: Actor { via: Some(via), ..self.actor }, ..self }
    }

    pub fn from_environment() -> Result<Client, String> {
        Ok(Client::at(socket_path_from_environment()?))
    }

    pub async fn connect() -> Result<Client, String> {
        let mut client = Client::from_environment()?;
        client.dial().await?;
        Ok(client)
    }

    async fn dial(&mut self) -> Result<&mut WebSocketStream<UnixStream>, String> {
        if self.websocket.is_none() {
            let stream = UnixStream::connect(&self.socket_path)
                .await
                .map_err(|error| format!("can't reach {NAME}d at {} ({error}); is it running?", self.socket_path.display()))?;
            let (websocket, _) = tokio_tungstenite::client_async(HANDSHAKE_URL, stream)
                .await
                .map_err(|error| format!("can't talk to {NAME}d: {error}"))?;
            self.websocket = Some(websocket);
        }
        Ok(self.websocket.as_mut().expect("just dialled"))
    }

    fn envelope_for(&self, action: Action, subject: Subject) -> Envelope {
        Envelope::new(self.actor.clone(), subject, Body::Action(action))
    }

    /// Asks once and waits as long as it takes: for the command line, which a person can stop.
    pub async fn ask(&mut self, command: Command) -> Result<Reply, String> {
        let (action, subject) = action_from_command(command);
        self.ask_action(action, subject).await
    }

    /// Like `ask`, for an action and what it's about.
    pub async fn ask_action(&mut self, action: Action, subject: Subject) -> Result<Reply, String> {
        let envelope = self.envelope_for(action, subject);
        self.ask_envelope(envelope).await
    }

    /// Sends an action envelope someone else made, as it is: the app's,
    /// which mints its own IDs. legiond decides who it's from.
    pub async fn ask_envelope(&mut self, envelope: Envelope) -> Result<Reply, String> {
        self.try_ask(&envelope).await.map_err(|failure| match failure {
            Failure::Dropped(reason) | Failure::Refused(reason) => reason,
        })
    }

    /// Always ends within `limit`, with an answer or an error. A dropped
    /// connection is retried once on a fresh one with the same envelope, so
    /// legiond doesn't run the call twice; a call that took too long isn't
    /// retried, and its connection is dropped so its late answer can't be
    /// read as a later call's.
    pub async fn ask_within(&mut self, command: Command, limit: Duration) -> Result<Reply, String> {
        let (action, subject) = action_from_command(command);
        let envelope = self.envelope_for(action, subject);
        let tries = async {
            match self.try_ask(&envelope).await {
                Err(Failure::Dropped(_)) => self.try_ask(&envelope).await,
                outcome => outcome,
            }
        };
        let outcome = timeout(limit, tries).await;
        match outcome {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(Failure::Refused(error))) => Err(error),
            Ok(Err(Failure::Dropped(reason))) => Err(didnt_answer(&reason)),
            Err(_) => {
                self.websocket = None;
                // The call may have reached legiond and run, so say not to ask blindly again.
                Err(didnt_answer(&format!("no reply within {} seconds; it may still be carried out, so check the log before asking again", limit.as_secs_f64())))
            }
        }
    }

    async fn try_ask(&mut self, envelope: &Envelope) -> Result<Reply, Failure> {
        let result = self.send_and_wait(envelope).await;
        if matches!(result, Err(Failure::Dropped(_))) {
            self.websocket = None;
        }
        result
    }

    async fn send_and_wait(&mut self, envelope: &Envelope) -> Result<Reply, Failure> {
        let text = serde_json::to_string(envelope).map_err(|error| Failure::Refused(error.to_string()))?;
        let websocket = self.dial().await.map_err(Failure::Dropped)?;
        websocket.send(Message::Text(text.into())).await.map_err(|error| Failure::Dropped(error.to_string()))?;
        loop {
            let Body::Result(result) = self.next_envelope().await.map_err(Failure::Dropped)?.body else { continue };
            if !answers(&result, envelope) {
                continue;
            }
            return match result.outcome {
                Outcome::Ok(reply) => Ok(reply),
                Outcome::Error(error) => Err(Failure::Refused(error)),
            };
        }
    }

    pub async fn next_envelope(&mut self) -> Result<Envelope, String> {
        let closed = || format!("{NAME}d closed the connection");
        loop {
            let message = self
                .websocket
                .as_mut()
                .ok_or_else(closed)?
                .next()
                .await
                .ok_or_else(closed)?
                .map_err(|error| error.to_string())?;
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).map_err(|error| format!("can't read {NAME}d's message: {error}"));
            }
        }
    }

    /// The next result or event, as today's message, for callers not yet on
    /// envelopes. Events today's messages can't say are skipped.
    pub async fn next_message(&mut self) -> Result<ServerMessage, String> {
        loop {
            let envelope = self.next_envelope().await?;
            let message = match envelope.body {
                Body::Result(ActionResult { reply_to, outcome, .. }) => Some(ServerMessage::Reply { id: reply_to.map(|id| id.to_string()).unwrap_or_default(), outcome }),
                Body::Event(_) => event_from_envelope(envelope).map(|event| ServerMessage::Event { event }),
                Body::Action(_) => None,
            };
            if let Some(message) = message {
                return Ok(message);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::{net::UnixListener, sync::mpsc};
    use ulid::Ulid;

    use super::*;

    const TEST_LIMIT: Duration = Duration::from_millis(200);

    /// What a fake legiond does with a connection.
    #[derive(Clone, Copy)]
    enum Behaviour {
        /// Reads the call and never answers.
        Silent,
        /// Reads the call, then closes.
        Drop,
        Answer,
    }

    struct FakeLegiond {
        socket_path: PathBuf,
        envelopes_seen: mpsc::UnboundedReceiver<Envelope>,
    }

    impl Drop for FakeLegiond {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    fn pong() -> Reply {
        Reply::Pong { version: "test".into() }
    }

    async fn read_envelope(websocket: &mut WebSocketStream<UnixStream>) -> Envelope {
        loop {
            if let Message::Text(text) = websocket.next().await.unwrap().unwrap() {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    async fn behave(stream: UnixStream, behaviour: Behaviour, envelopes_seen: mpsc::UnboundedSender<Envelope>) {
        let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let envelope = read_envelope(&mut websocket).await;
        envelopes_seen.send(envelope.clone()).unwrap();
        match behaviour {
            Behaviour::Silent => std::future::pending::<()>().await,
            Behaviour::Drop => drop(websocket),
            Behaviour::Answer => {
                let result = ActionResult { name: envelope.body.name(), reply_to: Some(envelope.id), outcome: Outcome::Ok(pong()) };
                let reply = Envelope::new(Actor::legion("fake"), Subject::default(), Body::Result(result));
                websocket.send(Message::Text(serde_json::to_string(&reply).unwrap().into())).await.unwrap();
                std::future::pending::<()>().await
            }
        }
    }

    /// Connection n (from 0) behaves as `behaviours[n]`; later ones answer.
    fn fake_legiond(name: &str, behaviours: Vec<Behaviour>) -> FakeLegiond {
        let socket_path = PathBuf::from(format!("/tmp/lgc-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (seen_sender, envelopes_seen) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            for connection in 0.. {
                let (stream, _) = listener.accept().await.unwrap();
                let behaviour = behaviours.get(connection).copied().unwrap_or(Behaviour::Answer);
                tokio::spawn(behave(stream, behaviour, seen_sender.clone()));
            }
        });
        FakeLegiond { socket_path, envelopes_seen }
    }

    #[tokio::test]
    async fn a_legiond_that_never_replies_ends_in_an_error() {
        let legiond = fake_legiond("silent", vec![Behaviour::Silent]);
        let mut client = Client::at(legiond.socket_path.clone());
        let error = client.ask_within(Command::Ping, TEST_LIMIT).await.unwrap_err();
        assert!(error.starts_with("Legion didn't answer:"), "{error}");
        assert!(client.websocket.is_none(), "a timed-out connection must not be reused");
    }

    #[tokio::test]
    async fn the_call_after_a_timeout_uses_a_fresh_connection() {
        let legiond = fake_legiond("after-timeout", vec![Behaviour::Silent]);
        let mut client = Client::at(legiond.socket_path.clone());
        client.ask_within(Command::Ping, TEST_LIMIT).await.unwrap_err();
        assert!(matches!(client.ask_within(Command::Ping, TEST_LIMIT).await, Ok(Reply::Pong { .. })));
    }

    #[tokio::test]
    async fn a_dropped_connection_is_retried_once_with_the_same_id() {
        let mut legiond = fake_legiond("dropped-once", vec![Behaviour::Drop]);
        let mut client = Client::at(legiond.socket_path.clone());
        assert!(matches!(client.ask_within(Command::Ping, TEST_LIMIT).await, Ok(Reply::Pong { .. })));
        let (first, second) = (legiond.envelopes_seen.recv().await.unwrap(), legiond.envelopes_seen.recv().await.unwrap());
        assert_eq!(first.id, second.id);
    }

    #[tokio::test]
    async fn a_connection_dropped_twice_is_an_error() {
        let legiond = fake_legiond("dropped-twice", vec![Behaviour::Drop, Behaviour::Drop]);
        let mut client = Client::at(legiond.socket_path.clone());
        let error = client.ask_within(Command::Ping, TEST_LIMIT).await.unwrap_err();
        assert!(error.starts_with("Legion didn't answer:"), "{error}");
    }

    #[tokio::test]
    async fn no_legiond_is_an_error_not_a_hang() {
        let mut client = Client::at(PathBuf::from("/tmp/lgc-nothing-here.sock"));
        let error = client.ask_within(Command::Ping, TEST_LIMIT).await.unwrap_err();
        assert!(error.starts_with("Legion didn't answer: can't reach"), "{error}");
    }

    #[tokio::test]
    async fn a_command_goes_out_as_its_action_from_whoever_the_client_is() {
        let mut legiond = fake_legiond("as-action", vec![]);
        let caller = Caller { deployment: "d_4f2".into(), position: "builder".into() };
        let mut client = Client::at_as(legiond.socket_path.clone(), Some(caller.clone())).via(Via::Mcp);
        client.ask(Command::MissionList { deployment: "d_4f2".into() }).await.unwrap();
        let sent = legiond.envelopes_seen.recv().await.unwrap();
        assert!(matches!(sent.body, Body::Action(Action::MissionList {})));
        assert_eq!(sent.subject.deployment.as_deref(), Some("d_4f2"));
        assert_eq!((sent.actor.caller(), sent.actor.via), (Some(caller), Some(Via::Mcp)));
    }

    #[test]
    fn a_result_answers_its_own_action_or_one_legiond_couldnt_read() {
        let action = Envelope::new(Actor::from_caller(None, Via::Cli), Subject::default(), Body::Action(Action::LegionPing {}));
        let result = |reply_to| ActionResult { name: "legion.ping".into(), reply_to, outcome: Outcome::Ok(pong()) };
        assert!(answers(&result(Some(action.id)), &action));
        assert!(answers(&result(None), &action));
        assert!(!answers(&result(Some(Ulid::new())), &action));
    }
}
