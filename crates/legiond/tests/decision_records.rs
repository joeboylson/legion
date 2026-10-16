//! An operator's handoff is kept as a decision in its deployment's store,
//! with who made it, and is judged held once the mission finishes.

mod common;

use std::path::PathBuf;

use common::{wait_for, ThrowawayLegion, OPERATOR};
use legion_proto::{tools::action_for_tool_call, Action, DecisionKind, DecisionOutcome, JudgmentReason, Subject};
use legion_store::{DecisionRecord, Store};
use legion_store_sqlite::SqliteStore;
use serde_json::json;

fn deployment_store_path(legion: &ThrowawayLegion, deployment: &str) -> PathBuf {
    let folder = legion.data_file("folders").read_dir().unwrap().flatten().next().expect("the folder's outside folder").path();
    folder.join("deployments").join(deployment).join("legion.db")
}

/// The deployment's decisions once `is_ready` says they're all written.
fn decisions_once(legion: &ThrowawayLegion, deployment: &str, is_ready: impl Fn(&[DecisionRecord]) -> bool) -> Vec<DecisionRecord> {
    let path = deployment_store_path(legion, deployment);
    wait_for(|| SqliteStore::open(&path).ok().and_then(|store| store.decisions(deployment, None).ok()).filter(|decisions| is_ready(decisions)))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handoff_to_done_is_a_decision_the_finish_judges_held() {
    let mut legion = ThrowawayLegion::start("decisions").await;
    legion.set_up_folder().await;
    let deployment = legion.start_operator_on_a_mission().await;
    let mission = legion.first_mission(&deployment).await;
    let arguments = json!({ "mission": mission.tail(), "next": "done", "note": "echoed" });
    let (handoff, about) = action_for_tool_call("handoff", &arguments, &deployment, OPERATOR).unwrap();
    legion.client_as(&deployment, OPERATOR).ask_action(handoff, about).await.unwrap();

    let made = decisions_once(&legion, &deployment, |decisions| !decisions.is_empty());
    let decision = &made[0].decision;
    assert_eq!((decision.kind, decision.choice.as_str(), decision.text.as_str()), (DecisionKind::Handoff, "done", "echoed"));
    assert_eq!((decision.decided_by.position.as_str(), decision.decided_by.operator.as_str()), (OPERATOR, OPERATOR));
    assert_eq!(decision.situation.mission_title, "tiny");
    assert_eq!(made[0].mission.as_ref(), Some(&mission));
    assert!(made[0].judgment.is_none(), "open until something shows how it went");

    legion.send(Action::MissionFinish {}, Subject::in_deployment(deployment.clone()).on_mission(mission.tail())).await;
    let judged = decisions_once(&legion, &deployment, |decisions| decisions.iter().all(|record| record.judgment.is_some()));
    let judgment = judged[0].judgment.unwrap();
    assert_eq!((judgment.outcome, judgment.reason), (DecisionOutcome::Held, JudgmentReason::MissionFinished));
}
