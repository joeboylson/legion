//! A mission_read call with no mission reads the one the caller's session holds.

mod common;

use common::{ThrowawayLegion, OPERATOR};
use legion_proto::{tools::command_for_tool_call, Reply, COMMANDER};
use serde_json::json;

#[tokio::test]
async fn mission_read_without_a_number_reads_the_held_mission() {
    let mut legion = ThrowawayLegion::start("held-read").await;
    legion.set_up_folder().await;
    let deployment = legion.start_operator_on_a_mission().await;
    let mut operator = legion.client_as(&deployment, OPERATOR).await;
    let read = command_for_tool_call("mission_read", &json!({}), &deployment, OPERATOR).unwrap();
    let Ok(Reply::Mission { mission, .. }) = operator.ask(read).await else { panic!("no mission") };
    assert_eq!(mission.number, 1);

    let mut commander = legion.client_as(&deployment, COMMANDER).await;
    let read = command_for_tool_call("mission_read", &json!({}), &deployment, COMMANDER).unwrap();
    assert!(commander.ask(read).await.unwrap_err().contains("holds no mission"));
}
