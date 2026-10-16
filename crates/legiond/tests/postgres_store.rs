//! legiond keeping its deployments in Postgres when the machine says so.

mod common;

use common::ThrowawayLegion;
use legion_store::Store;
use legion_store_postgres::{
    testing::{test_connection_file, throwaway_database, unique_test_schema_name},
    PostgresStore,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_deployment_and_its_mission_land_in_postgres() {
    let Some(connection_file) = test_connection_file() else { return };
    let schema = unique_test_schema_name();
    // Made first so it's dropped last, after legiond has stopped.
    let database = throwaway_database(&connection_file, &schema);
    let machine_settings = serde_json::json!({
        "webPort": 0,
        "store": { "adapter": "postgres", "connectionFile": connection_file, "schema": schema },
    });
    let mut legion = ThrowawayLegion::start_with_settings("postgres", &machine_settings).await;
    legion.set_up_folder().await;
    let deployment = legion.start_deployment_with_a_mission().await;

    let store_names = database.store_names_starting_with("").unwrap();
    assert_eq!(store_names.len(), 1);
    assert!(store_names[0].ends_with(&format!("/{deployment}")), "named for its folder and itself: {}", store_names[0]);
    let store = PostgresStore::open(database.clone(), &store_names[0]);
    let deployment_ids: Vec<String> = store.deployments().unwrap().into_iter().map(|kept| kept.id).collect();
    assert_eq!(deployment_ids, [deployment.clone()]);
    let mission_titles: Vec<String> = store.mission_records(&deployment).unwrap().into_iter().map(|mission| mission.title).collect();
    assert_eq!(mission_titles, ["tiny"]);
    let mut sqlite_databases = legion.data_file("folders").read_dir().unwrap().flatten().map(|folder| folder.path().join("deployments").join(&deployment).join("legion.db"));
    assert!(sqlite_databases.all(|path| !path.exists()), "nothing went to SQLite");
}
