//! A mission lands onto main three ways: its operator handing off to done,
//! the commander's mark_done tool, and the admin's mark-done command.

mod common;

use std::process::Command as Process;

use common::ThrowawayLegion;
use legion_proto::{tools::action_for_tool_call, Action, EntryKind, LogFilter, MissionStatus, Reply, Subject, COMMANDER};
use serde_json::json;

const LANDED_FILE: &str = "landed.txt";

fn git(folder: &std::path::Path, arguments: &[&str]) -> String {
    let output = Process::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@test"])
        .args(arguments)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A deployment whose one mission has an operator's commit on its branch.
async fn mission_with_a_commit(name: &str) -> (ThrowawayLegion, String) {
    let mut legion = ThrowawayLegion::start(name).await;
    legion.set_up_folder().await;
    let deployment = legion.start_operator_on_a_mission().await;
    let worktrees = git(&legion.repo, &["worktree", "list", "--porcelain"]);
    let worktree = worktrees.lines().filter_map(|line| line.strip_prefix("worktree ")).find(|path| path.contains("worktrees")).unwrap().to_string();
    std::fs::write(std::path::Path::new(&worktree).join(LANDED_FILE), "work").unwrap();
    git(std::path::Path::new(&worktree), &["add", LANDED_FILE]);
    git(std::path::Path::new(&worktree), &["commit", "-q", "-m", "feat: work"]);
    (legion, deployment)
}

async fn status_of(legion: &mut ThrowawayLegion, deployment: &str) -> MissionStatus {
    let key = legion.first_mission(deployment).await.tail().to_string();
    let Reply::Mission { mission, .. } = legion.send(Action::MissionRead {}, Subject::in_deployment(deployment).on_mission(key)).await else { panic!("no mission") };
    mission.status
}

fn has_landed(legion: &ThrowawayLegion) -> bool {
    legion.repo.join(LANDED_FILE).exists()
}

async fn entries(legion: &mut ThrowawayLegion, deployment: &str) -> Vec<legion_proto::Entry> {
    let filter = LogFilter { mission: Some(legion.first_mission(deployment).await.into()), ..Default::default() };
    let Reply::Entries { entries } = legion.send(Action::LogRead { filter }, Subject::in_deployment(deployment)).await else { panic!("no log") };
    entries
}

#[tokio::test]
async fn a_handoff_to_done_marks_it_done_and_the_finish_lands_it() {
    let (mut legion, deployment) = mission_with_a_commit("handoff-done").await;
    let mission = legion.first_mission(&deployment).await;
    let arguments = json!({ "mission": mission.tail(), "next": "done", "note": "all checks passed" });
    let (handoff, about) = action_for_tool_call("handoff", &arguments, &deployment, OPERATOR_POSITION).unwrap();
    legion.send(handoff, about).await;
    assert_eq!(status_of(&mut legion, &deployment).await, MissionStatus::Done);
    let done = entries(&mut legion, &deployment).await.into_iter().find(|entry| entry.kind == EntryKind::Done).unwrap();
    assert_eq!(done.text, "all checks passed");
    assert!(!has_landed(&legion));
    legion.send(Action::MissionFinish {}, Subject::in_deployment(deployment).on_mission(mission)).await;
    assert!(has_landed(&legion));
}

#[tokio::test]
async fn the_commanders_mark_done_tool_lands_the_mission() {
    let (mut legion, deployment) = mission_with_a_commit("tool-done").await;
    let mission = legion.first_mission(&deployment).await;
    let arguments = json!({ "mission": mission.tail().to_lowercase(), "why": "the checker handed off to done" });
    let (mark_done, about) = action_for_tool_call("mark_done", &arguments, &deployment, COMMANDER).unwrap();
    legion.send(mark_done, about).await;
    assert_eq!(status_of(&mut legion, &deployment).await, MissionStatus::Done);
    assert!(has_landed(&legion));
}

#[tokio::test]
async fn the_admins_mark_done_lands_the_mission_and_logs_who_and_why() {
    let (mut legion, deployment) = mission_with_a_commit("admin-done").await;
    let mission = legion.first_mission(&deployment).await;
    legion.send(Action::MissionDone { why: "operator forgot".into() }, Subject::in_deployment(deployment.clone()).on_mission(mission)).await;
    assert!(has_landed(&legion));
    let marked = entries(&mut legion, &deployment).await.into_iter().find(|entry| entry.kind == EntryKind::Done).unwrap();
    assert_eq!((marked.from.as_str(), marked.text.as_str()), (legion_proto::HUMAN, "marked done by admin: operator forgot"));
}

#[tokio::test]
async fn marking_a_done_mission_done_again_is_refused() {
    let (mut legion, deployment) = mission_with_a_commit("twice-done").await;
    let mission = legion.first_mission(&deployment).await.tail().to_string();
    let on_mission = Subject::in_deployment(deployment).on_mission(mission);
    legion.send(Action::MissionDone { why: "first".into() }, on_mission.clone()).await;
    let again = legion.client.ask_action(Action::MissionDone { why: "second".into() }, on_mission).await;
    assert!(again.unwrap_err().contains("already done"));
}

const OPERATOR_POSITION: &str = common::OPERATOR;
