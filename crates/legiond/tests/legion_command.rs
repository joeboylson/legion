//! The `legion` command and Legion's tools against a throwaway Legion: each
//! sends its action, and the words are the action's (`legion folder add`
//! sends `folder.add`).

mod common;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command as Process, Output, Stdio},
};

use common::{binary_folder, ThrowawayLegion};
use legion_proto::{Action, EntryKind, LogFilter, Reply, Subject, COMMANDER, ENV_DEPLOYMENT, ENV_POSITION, ENV_SOCKET, NAME};
use serde_json::{json, Value};

const DEPLOYMENT_NAME: &str = "first";
const MISSION_TITLE: &str = "Add a login page";
/// One of the starting team `legion folder add` sets up.
const STARTING_OPERATOR: &str = "builder";
const NOTE: &str = "started on the form";
const MESSAGE: &str = "Start with the form.";
const LATER_CHECK: &str = "npm test";

fn legion_binary() -> PathBuf {
    let binary = binary_folder().join(NAME);
    assert!(binary.exists(), "build the workspace first: {} is missing", binary.display());
    binary
}

/// `legion` with only what a person's shell would give it, talking to this Legion.
fn legion_in(legion: &ThrowawayLegion, folder: &Path) -> Process {
    let mut command = Process::new(legion_binary());
    command.env_clear().env("HOME", &legion.home).env("PATH", "/usr/bin:/bin").env(ENV_SOCKET, &legion.socket).current_dir(folder);
    command
}

fn succeeded(output: Output) -> String {
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{said}{}", String::from_utf8_lossy(&output.stderr));
    said
}

fn run_legion(legion: &ThrowawayLegion, arguments: &[&str]) -> String {
    succeeded(legion_in(legion, &legion.repo).args(arguments).stdin(Stdio::null()).output().unwrap())
}

/// One tool call through `legion mcp`, as the session at `position`; its result.
fn call_tool(legion: &ThrowawayLegion, deployment: &str, position: &str, tool: &str, arguments: Value) -> Value {
    let mut server = legion_in(legion, &legion.repo)
        .arg("mcp")
        .env(ENV_DEPLOYMENT, deployment)
        .env(ENV_POSITION, position)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } });
    server.stdin.take().unwrap().write_all(format!("{call}\n").as_bytes()).unwrap();
    let said = succeeded(server.wait_with_output().unwrap());
    let answer: Value = serde_json::from_str(said.lines().next().expect("no answer")).unwrap();
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    answer["result"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_sets_up_starts_and_adds_and_an_operators_tool_works() {
    let mut legion = ThrowawayLegion::start("cli-words").await;

    run_legion(&legion, &["folder", "add", "--check", "true"]);
    let Reply::FolderDetail { detail } = legion.send(Action::FolderRead {}, Subject::in_folder(legion.folder())).await else { panic!("no folder") };
    assert_eq!(detail.check.as_deref(), Some("true"));
    assert!(detail.operators.iter().any(|operator| operator.name == STARTING_OPERATOR), "{:?}", detail.operators);
    run_legion(&legion, &["settings", "set", "--check", LATER_CHECK]);
    let Reply::FolderDetail { detail } = legion.send(Action::FolderRead {}, Subject::in_folder(legion.folder())).await else { panic!("no folder") };
    assert_eq!(detail.check.as_deref(), Some(LATER_CHECK));

    run_legion(&legion, &["deployment", "start", "--pipeline", "none", "--name", DEPLOYMENT_NAME]);
    let Reply::Deployments { deployments } = legion.send(Action::DeploymentList {}, Subject::default()).await else { panic!("no deployments") };
    let deployment = deployments.into_iter().find(|deployment| deployment.name == DEPLOYMENT_NAME).expect("the started deployment").id;

    run_legion(&legion, &["mission", "add", "--title", MISSION_TITLE, "--text", "A form and a button."]);
    let mission = legion.first_mission(&deployment).await;
    let Reply::Missions { missions } = legion.send(Action::MissionList {}, Subject::in_deployment(deployment.clone())).await else { panic!("no missions") };
    assert_eq!(missions[0].title, MISSION_TITLE);

    run_legion(&legion, &["entry", "post", "--to", COMMANDER, "--text", MESSAGE]);
    let messages = LogFilter { kinds: Some(vec![EntryKind::Message]), ..LogFilter::default() };
    let Reply::Entries { entries } = legion.send(Action::LogRead { filter: messages }, Subject::in_deployment(deployment.clone())).await else { panic!("no log") };
    assert!(entries.iter().any(|entry| entry.text == MESSAGE && entry.to.as_deref() == Some(COMMANDER)), "{entries:?}");

    call_tool(&legion, &deployment, COMMANDER, "start", json!({ "operator": STARTING_OPERATOR, "mission": mission.tail() }));
    assert!(legion.sessions(&deployment).await.iter().any(|session| session.position == STARTING_OPERATOR));
    call_tool(&legion, &deployment, STARTING_OPERATOR, "note", json!({ "text": NOTE, "mission": mission.tail() }));
    let filter = LogFilter { kinds: Some(vec![EntryKind::Note]), ..LogFilter::default() };
    let Reply::Entries { entries } = legion.send(Action::LogRead { filter }, Subject::in_deployment(deployment)).await else { panic!("no log") };
    assert!(entries.iter().any(|entry| entry.text == NOTE && entry.from == STARTING_OPERATOR), "{entries:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_help_lists_the_action_words() {
    let legion = ThrowawayLegion::start("cli-help").await;
    let help = run_legion(&legion, &["--help"]);
    ["folder", "settings", "entry"].iter().for_each(|noun| assert!(help.contains(&format!("  {noun} ")), "{help}"));
    ["setup", "answer", "send"].iter().for_each(|old| assert!(!help.contains(&format!("  {old} ")), "{help}"));
    let channel_help = run_legion(&legion, &["channel", "--help"]);
    assert!(channel_help.contains("permissions") && !channel_help.contains("switch"), "{channel_help}");
    let deployment_help = run_legion(&legion, &["deployment", "--help"]);
    assert!(deployment_help.contains("rename") && deployment_help.contains("repipe"), "{deployment_help}");
}
