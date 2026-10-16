//! The Postgres store against the behavior every store adapter must show,
//! each behavior in its own throwaway schema on the test database.

use legion_store_postgres::testing::fresh_test_store;

legion_store::store_behavior_tests!(match fresh_test_store() {
    Some(store) => store,
    None => return,
});
