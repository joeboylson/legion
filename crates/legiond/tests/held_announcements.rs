//! A callout doesn't start a turn in a Claude session: it waits for the
//! session's next real prompt and goes with it.

mod common;

use common::{ThrowawayLegion, OPERATOR};
use legion_proto::{Command, EntryKind, NewEntry, COMMANDER};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

const CALLOUT: &str = "port 3000 is taken";
const MESSAGE: &str = "please rebase";

async fn inbox(socket: &std::path::Path, session: &str) -> String {
    let mut stream = UnixStream::connect(socket).await.unwrap();
    stream.write_all(format!("GET /sessions/{session}/inbox HTTP/1.1\r\nHost: legiond\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    reply
}

#[tokio::test]
async fn a_callout_waits_for_the_next_real_prompt() {
    let mut legion = ThrowawayLegion::start("held-callout").await;
    legion.set_up_folder().await;
    let deployment = legion.start_operator_on_a_mission().await;
    let record = legion.record_of(OPERATOR);
    let session = record.lines().find_map(|line| line.strip_prefix("env: LEGION_ADDON_SESSION=")).unwrap().to_string();
    let socket = legion.data_file("legiond.sock");
    // The callout is committed; the throwaway HOME has no git identity.
    for (key, value) in [("user.name", "test"), ("user.email", "test@test")] {
        assert!(std::process::Command::new("git").args(["config", key, value]).current_dir(&legion.repo).status().unwrap().success());
    }

    let mut commander = legion.client_as(&deployment, COMMANDER).await;
    commander.ask(Command::Callout { deployment: deployment.clone(), text: CALLOUT.into() }).await.unwrap();
    let held = inbox(&socket, &session).await;
    assert!(held.starts_with("HTTP/1.1 204"), "a heads-up alone wakes no one: {held}");

    let message = NewEntry { kind: EntryKind::Message, mission: Some(1), to: Some(OPERATOR.into()), text: MESSAGE.into(), answers: None };
    commander.ask(Command::Post { deployment, entry: message }).await.unwrap();
    let handed = inbox(&socket, &session).await;
    let (callout_at, message_at) = (handed.find(CALLOUT), handed.find(MESSAGE));
    assert!(callout_at.is_some() && callout_at < message_at, "the heads-up goes first, with the message: {handed}");
    let again = inbox(&socket, &session).await;
    assert!(again.starts_with("HTTP/1.1 204"), "handed once: {again}");
}
