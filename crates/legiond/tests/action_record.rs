//! What legiond does lands in the action record of the deployment it's
//! about, scrubbed: an action that changes something with its result, and
//! the events it led to, but no reads.

mod common;

use std::path::PathBuf;

use common::{wait_for, ThrowawayLegion};
use legion_proto::{Action, Body, Envelope, EventBody, Subject};
use legion_store::{Store, RECORD_START};
use legion_store_postgres::{
    testing::{test_connection_file, throwaway_database, unique_test_schema_name},
    PostgresStore,
};
use legion_store_sqlite::SqliteStore;

const RECORDED_TITLE: &str = "recorded";
const LAST_TITLE: &str = "written last";
const SECRET_BODY: &str = "Use sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789 to call it.";
const SCRUBBED_BODY: &str = "Use [scrubbed: anthropic key] to call it.";
const RECORD_READ_LIMIT: usize = 1000;

/// None while legiond is still writing to it.
fn record_of(store: &dyn Store) -> Option<Vec<Envelope>> {
    let recorded = store.envelopes_after(RECORD_START, RECORD_READ_LIMIT).ok()?;
    Some(recorded.into_iter().map(|recorded| recorded.envelope).collect())
}

/// The record once the last add is in it.
fn record_up_to_the_last_add(store: &dyn Store) -> Vec<Envelope> {
    wait_for(|| record_of(store).filter(|record| record.iter().any(|envelope| is_mission_add_titled(envelope, LAST_TITLE))))
}

fn is_mission_add_titled(envelope: &Envelope, wanted: &str) -> bool {
    matches!(&envelope.body, Body::Action(Action::MissionAdd { title, .. }) if title == wanted)
}

/// Adds a mission with a secret in it, lists the missions, then adds one
/// more: once that last one is recorded, so is everything before it.
async fn add_then_list(legion: &mut ThrowawayLegion, deployment: &str) {
    let in_deployment = Subject::in_deployment(deployment);
    legion.send(Action::MissionAdd { title: RECORDED_TITLE.into(), body: SECRET_BODY.into() }, in_deployment.clone()).await;
    legion.send(Action::MissionList {}, in_deployment.clone()).await;
    legion.send(Action::MissionAdd { title: LAST_TITLE.into(), body: "Say echo.".into() }, in_deployment).await;
}

/// The add, its result straight after, and its `entry.added` are there,
/// scrubbed; the list isn't.
fn check_the_record(record: &[Envelope]) {
    let add_at = record.iter().position(|envelope| is_mission_add_titled(envelope, RECORDED_TITLE)).expect("the add is recorded");
    let add = &record[add_at];
    assert!(matches!(&add.body, Body::Action(Action::MissionAdd { body, .. }) if body == SCRUBBED_BODY), "scrubbed: {add:?}");
    assert!(matches!(&record[add_at + 1].body, Body::Result(result) if result.reply_to == Some(add.id)), "its result straight after: {:?}", record[add_at + 1]);
    let is_its_entry = |envelope: &Envelope| matches!(&envelope.body, Body::Event(EventBody::EntryAdded { entry }) if entry.text == RECORDED_TITLE) && envelope.cause == Some(add.id);
    assert!(record.iter().any(is_its_entry), "the entry it added");
    assert!(!record.iter().any(|envelope| envelope.body.name() == "mission.list"), "no reads");
}

fn sqlite_record_of(legion: &ThrowawayLegion, deployment: &str) -> PathBuf {
    let folder = legion.data_file("folders").read_dir().unwrap().flatten().next().expect("the folder's outside folder").path();
    folder.join("deployments").join(deployment).join("legion.db")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_add_and_its_entry_are_recorded_in_the_deployments_store_and_a_list_is_not() {
    let mut legion = ThrowawayLegion::start("record").await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    add_then_list(&mut legion, &deployment).await;

    let store = wait_for(|| SqliteStore::open(&sqlite_record_of(&legion, &deployment)).ok());
    check_the_record(&record_up_to_the_last_add(&store));
    let machine_store = wait_for(|| SqliteStore::open(&legion.data_file("machine.db")).ok());
    let machine_record = wait_for(|| record_of(&machine_store));
    assert!(machine_record.iter().any(|envelope| envelope.body.name() == "folder.add"), "what's about no deployment goes in the machine's record");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_lands_in_postgres_as_it_happens() {
    let Some(connection_file) = test_connection_file() else { return };
    let schema = unique_test_schema_name();
    // Made first so it's dropped last, after legiond has stopped.
    let database = throwaway_database(&connection_file, &schema);
    let machine_settings = serde_json::json!({
        "webPort": 0,
        "store": { "adapter": "postgres", "connectionFile": connection_file, "schema": schema },
    });
    let mut legion = ThrowawayLegion::start_with_settings("record-pg", &machine_settings).await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;
    add_then_list(&mut legion, &deployment).await;

    let store_name = database.store_names_starting_with("").unwrap().into_iter().find(|name| name.ends_with(&format!("/{deployment}"))).unwrap();
    let store = PostgresStore::open(database.clone(), &store_name);
    check_the_record(&record_up_to_the_last_add(&store));
}
