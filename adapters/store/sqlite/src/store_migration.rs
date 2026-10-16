//! Bringing a database from before missions had ULIDs up to date: each
//! numbered mission gets an ID, and every table that names a mission by its
//! number is rebuilt to name it by that ID.

use std::time::{Duration, SystemTime};

use legion_proto::MissionId;
use rusqlite::{params, Connection};
use ulid::Generator;

use crate::schema::SCHEMA;

/// Tables that named missions by number, renamed out of the way while the
/// schema makes them anew, then copied across. Each copy reads the old table
/// as `old` and the new IDs as `ids`. A table an old enough database never
/// had is left out.
const NUMBERED_TABLES: &[(&str, &str)] = &[
    ("missions", "INSERT INTO missions (id, deployment, title, file) SELECT ids.id, old.deployment, old.title, old.file FROM {old} old JOIN mission_ids ids ON ids.number = old.number"),
    (
        "entries",
        "INSERT INTO entries (id, deployment, at_ms, mission, from_position, to_position, kind, text, answers)
         SELECT old.id, old.deployment, old.at_ms, ids.id, old.from_position, old.to_position, old.kind, old.text, old.answers
         FROM {old} old LEFT JOIN mission_ids ids ON ids.number = old.mission",
    ),
    (
        "worktrees",
        "INSERT INTO worktrees (mission, path, branch, base, base_commit, is_removed)
         SELECT ids.id, old.path, old.branch, old.base, old.base_commit, old.is_removed FROM {old} old JOIN mission_ids ids ON ids.number = old.mission",
    ),
    (
        "parts",
        "INSERT INTO parts (mission, number, brief, path, branch, is_merged)
         SELECT ids.id, old.number, old.brief, old.path, old.branch, old.is_merged FROM {old} old JOIN mission_ids ids ON ids.number = old.mission",
    ),
    (
        "running_sessions",
        "INSERT INTO running_sessions (deployment, position, mission, part, session_id)
         SELECT old.deployment, old.position, ids.id, old.part, old.session_id FROM {old} old LEFT JOIN mission_ids ids ON ids.number = old.mission",
    ),
];

/// The one sanctioned exception to entries never changing: they're dropped
/// here and the schema puts them back once the log is copied.
const DROP_ENTRY_GUARDS: &str = "
DROP TRIGGER IF EXISTS entries_never_change;
DROP TRIGGER IF EXISTS entries_removed_only_when_closed;
DROP INDEX IF EXISTS entries_by_deployment;
";

/// When each mission was made, by number: its earliest log entry, or its
/// deployment's start when it has none.
const MISSION_BIRTHS: &str = "
SELECT missions.number, COALESCE(first_entries.at_ms, deployments.started_ms, 0)
FROM missions
LEFT JOIN (SELECT mission, MIN(at_ms) AS at_ms FROM entries WHERE mission IS NOT NULL GROUP BY mission) first_entries ON first_entries.mission = missions.number
LEFT JOIN deployments ON deployments.id = missions.deployment
ORDER BY missions.number";

fn database_error(error: rusqlite::Error) -> String {
    format!("database: converting mission numbers: {error}")
}

fn numbered_name(table: &str) -> String {
    format!("{table}_numbered")
}

pub fn has_numbered_missions(database: &Connection) -> Result<bool, String> {
    database
        .query_row("SELECT EXISTS (SELECT 1 FROM pragma_table_info('missions') WHERE name = 'number')", [], |row| row.get(0))
        .map_err(database_error)
}

/// IDs for missions in number order, each from when it was made. The
/// generator steps up from the last ID when a mission seems older than the
/// one before, so the IDs keep the numbers' order.
pub fn mission_ids_in_number_order(births: &[(i64, i64)]) -> Result<Vec<(i64, MissionId)>, String> {
    let mut generator = Generator::new();
    births
        .iter()
        .map(|&(number, made_ms)| {
            let made_at = SystemTime::UNIX_EPOCH + Duration::from_millis(u64::try_from(made_ms).unwrap_or_default());
            let ulid = generator.generate_from_datetime(made_at).map_err(|error| format!("can't make an ID for mission {number}: {error}"))?;
            Ok((number, MissionId::new(ulid.to_string())))
        })
        .collect()
}

fn table_exists(database: &Connection, table: &str) -> Result<bool, String> {
    database
        .query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [table], |row| row.get(0))
        .map_err(database_error)
}

/// Runs inside the caller's transaction, so a failure leaves the database as it was.
pub fn convert_mission_numbers(database: &Connection) -> Result<(), String> {
    let births: Vec<(i64, i64)> = {
        let mut statement = database.prepare(MISSION_BIRTHS).map_err(database_error)?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).map_err(database_error)?;
        rows.collect::<Result<_, _>>().map_err(database_error)?
    };
    let mission_ids = mission_ids_in_number_order(&births)?;
    database.execute_batch("CREATE TEMP TABLE mission_ids (number INTEGER PRIMARY KEY, id TEXT NOT NULL)").map_err(database_error)?;
    mission_ids
        .iter()
        .try_for_each(|(number, id)| database.execute("INSERT INTO mission_ids (number, id) VALUES (?1, ?2)", params![number, id.as_str()]).map(|_| ()))
        .map_err(database_error)?;

    let present_tables: Vec<&(&str, &str)> = NUMBERED_TABLES
        .iter()
        .map(|table| table_exists(database, table.0).map(|exists| exists.then_some(table)))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    database.execute_batch(DROP_ENTRY_GUARDS).map_err(database_error)?;
    present_tables
        .iter()
        .try_for_each(|(table, _)| database.execute_batch(&format!("ALTER TABLE {table} RENAME TO {}", numbered_name(table))))
        .map_err(database_error)?;
    database.execute_batch(SCHEMA).map_err(database_error)?;
    present_tables
        .iter()
        .try_for_each(|(table, copy)| database.execute_batch(&copy.replace("{old}", &numbered_name(table))))
        .map_err(database_error)?;
    // Entry IDs must keep counting from where they were, not from the
    // highest left, or a removed deployment's IDs would be handed out again.
    database
        .execute_batch(&format!(
            "DELETE FROM sqlite_sequence WHERE name = 'entries';
             INSERT INTO sqlite_sequence (name, seq) SELECT 'entries', seq FROM sqlite_sequence WHERE name = '{}';",
            numbered_name("entries")
        ))
        .map_err(database_error)?;
    // Missions go last: foreign keys are on, and the others point at them.
    present_tables
        .iter()
        .rev()
        .try_for_each(|(table, _)| database.execute_batch(&format!("DROP TABLE {}", numbered_name(table))))
        .map_err(database_error)?;
    database.execute_batch("DROP TABLE temp.mission_ids").map_err(database_error)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use legion_proto::{EntryKind, LogFilter, MissionStatus, NewEntry};
    use legion_store::Store;
    use ulid::Ulid;

    use super::*;
    use crate::SqliteStore;

    /// The schema as it was while missions had numbers.
    const NUMBERED_SCHEMA: &str = "
    CREATE TABLE deployments (id TEXT PRIMARY KEY, name TEXT NOT NULL, pipeline TEXT NOT NULL, started_ms INTEGER NOT NULL, closed_ms INTEGER);
    CREATE TABLE missions (number INTEGER PRIMARY KEY, deployment TEXT NOT NULL REFERENCES deployments(id), title TEXT NOT NULL, file TEXT NOT NULL);
    CREATE TABLE entries (
        id INTEGER PRIMARY KEY AUTOINCREMENT, deployment TEXT NOT NULL REFERENCES deployments(id), at_ms INTEGER NOT NULL, mission INTEGER,
        from_position TEXT NOT NULL, to_position TEXT, kind TEXT NOT NULL, text TEXT NOT NULL, answers INTEGER
    );
    CREATE INDEX entries_by_deployment ON entries(deployment, id);
    CREATE TRIGGER entries_never_change BEFORE UPDATE ON entries BEGIN SELECT RAISE(ABORT, 'deployment log entries never change'); END;
    CREATE TRIGGER entries_removed_only_when_closed BEFORE DELETE ON entries
        WHEN (SELECT closed_ms FROM deployments WHERE id = OLD.deployment) IS NULL
        BEGIN SELECT RAISE(ABORT, 'deployment log entries are only removed with their closed deployment'); END;
    CREATE TABLE delivered_entries (entry INTEGER PRIMARY KEY);
    CREATE TABLE worktrees (
        mission INTEGER PRIMARY KEY REFERENCES missions(number), path TEXT NOT NULL, branch TEXT NOT NULL,
        base TEXT NOT NULL, base_commit TEXT NOT NULL, is_removed INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE parts (
        mission INTEGER NOT NULL REFERENCES missions(number), number INTEGER NOT NULL, brief TEXT NOT NULL,
        path TEXT NOT NULL, branch TEXT NOT NULL, is_merged INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (mission, number)
    );
    CREATE TABLE running_sessions (
        deployment TEXT NOT NULL, position TEXT NOT NULL, mission INTEGER, part INTEGER, session_id TEXT NOT NULL, PRIMARY KEY (deployment, position)
    );";

    /// Mission 2's first entry is older than mission 1's, and mission 3 has
    /// none and an even older deployment, so their times alone would sort
    /// them backwards. Mission 99 is gone but an entry still names it.
    const NUMBERED_DATA: &str = "
    INSERT INTO deployments VALUES ('a', 'first', 'feature', 1000, NULL), ('b', 'second', 'feature', 500, NULL);
    INSERT INTO missions VALUES (1, 'a', 'One', '/m/0001-one.md'), (2, 'a', 'Two', '/m/0002-two.md'), (3, 'b', 'Three', '/m/0003-three.md');
    INSERT INTO entries VALUES
        (1, 'a', 3000, 1, 'builder', NULL, 'session_started', 'builder started on mission 1', NULL),
        (2, 'a', 2000, 2, 'admin', 'commander', 'mission_added', 'Two', NULL),
        (3, 'a', 4000, NULL, 'commander', NULL, 'note', 'about nothing', NULL),
        (4, 'a', 4500, 99, 'commander', NULL, 'note', 'about a mission long gone', NULL);
    UPDATE sqlite_sequence SET seq = 10 WHERE name = 'entries';
    INSERT INTO delivered_entries VALUES (2);
    INSERT INTO worktrees VALUES (1, '/wt/0001-one', 'mission/0001-one', 'main', 'abc123', 0);
    INSERT INTO parts VALUES (1, 1, 'the half', '/wt/0001-one--part-1', 'mission/0001-one--part-1', 1);
    INSERT INTO running_sessions VALUES ('a', 'builder', 1, 1, 'session-1'), ('a', 'commander', NULL, NULL, 'session-0');";

    fn database_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("legion-migration-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    fn numbered_database(name: &str) -> PathBuf {
        let path = database_path(name);
        let database = Connection::open(&path).unwrap();
        database.execute_batch(NUMBERED_SCHEMA).unwrap();
        database.execute_batch(NUMBERED_DATA).unwrap();
        path
    }

    fn mission_ids_of(store: &SqliteStore) -> Vec<MissionId> {
        [store.mission_ids("a").unwrap(), store.mission_ids("b").unwrap()].concat()
    }

    #[test]
    fn ids_keep_the_numbers_order_even_when_the_times_run_backwards() {
        let ids = mission_ids_in_number_order(&[(1, 3000), (2, 2000), (3, 500), (4, 9000)]).unwrap();
        let numbers: Vec<i64> = ids.iter().map(|(number, _)| *number).collect();
        let mut sorted = ids.clone();
        sorted.sort_by(|first, second| first.1.cmp(&second.1));
        assert_eq!(numbers, [1, 2, 3, 4]);
        assert_eq!(sorted, ids);
        let made_ms: Vec<u64> = ids.iter().map(|(_, id)| Ulid::from_string(id.as_str()).unwrap().timestamp_ms()).collect();
        assert_eq!((made_ms[0], made_ms[3]), (3000, 9000), "each is made when its mission was, unless that would sort it too early");
    }

    #[test]
    fn a_numbered_database_converts_every_table_in_number_order() {
        let path = numbered_database("converts");
        let store = SqliteStore::open(&path).unwrap();

        let missions = [store.missions("a").unwrap(), store.missions("b").unwrap()].concat();
        let titles: Vec<&str> = missions.iter().map(|mission| mission.title.as_str()).collect();
        assert_eq!(titles, ["One", "Two", "Three"]);
        let ids: Vec<MissionId> = missions.iter().map(|mission| mission.id.clone()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(sorted, ids, "the IDs sort as the numbers did");
        assert!(ids.iter().all(|id| Ulid::from_string(id.as_str()).is_ok()));
        assert_eq!(Ulid::from_string(ids[0].as_str()).unwrap().timestamp_ms(), 3000, "made when its first entry was");
        assert_eq!(missions[0].file, "/m/0001-one.md", "the file keeps its name");
        assert_eq!((missions[0].status, missions[0].holder.as_deref()), (MissionStatus::Started, Some("builder")));
        assert_eq!(missions[1].status, MissionStatus::Waiting);

        let entry_missions: Vec<Option<MissionId>> = store.entries("a", &LogFilter::default()).unwrap().into_iter().map(|entry| entry.mission).collect();
        assert_eq!(entry_missions, [Some(ids[0].clone()), Some(ids[1].clone()), None, None], "a gone mission's number has nothing to become");

        let worktree = store.worktree(&ids[0]).unwrap().unwrap();
        assert_eq!((worktree.path.as_str(), worktree.branch.as_str(), worktree.base_commit.as_str()), ("/wt/0001-one", "mission/0001-one", "abc123"));
        let parts = store.parts(&ids[0]).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!((&parts[0].part.mission, parts[0].part.number, parts[0].part.is_merged, parts[0].branch.as_str()), (&ids[0], 1, true, "mission/0001-one--part-1"));

        let running: Vec<(String, Option<MissionId>, Option<u32>)> =
            store.running_sessions("a").unwrap().into_iter().map(|session| (session.position, session.mission, session.part)).collect();
        assert_eq!(running, [("builder".to_string(), Some(ids[0].clone()), Some(1)), ("commander".to_string(), None, None)]);

        let note = NewEntry { kind: EntryKind::Note, mission: Some(ids[2].clone().into()), to: None, text: "after".into(), answers: None };
        assert_eq!(store.add_entry("b", "commander", &note).unwrap().id, 11, "entry IDs count on from where they were");
        drop(store);

        let database = Connection::open(&path).unwrap();
        let schema_version: i64 = database.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(schema_version, 1);
        assert!(database.execute("UPDATE entries SET text = 'changed'", []).is_err(), "entries are guarded again");
        assert!(database.execute("DELETE FROM entries WHERE deployment = 'a'", []).is_err());
        let leftover_tables: i64 = database.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%numbered%' OR name = 'mission_ids'", [], |row| row.get(0)).unwrap();
        assert_eq!(leftover_tables, 0);
        let has_index: bool = database.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'entries_by_deployment')", [], |row| row.get(0)).unwrap();
        assert!(has_index);
        let delivered: Vec<i64> = database.prepare("SELECT entry FROM delivered_entries").unwrap().query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(delivered, [2]);
        assert!(!has_numbered_missions(&database).unwrap());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn opening_a_converted_database_again_changes_nothing() {
        let path = numbered_database("again");
        let first_ids = mission_ids_of(&SqliteStore::open(&path).unwrap());
        let reopened = SqliteStore::open(&path).unwrap();
        assert_eq!(mission_ids_of(&reopened), first_ids);
        let entry_missions: Vec<Option<MissionId>> = reopened.entries("a", &LogFilter::default()).unwrap().into_iter().map(|entry| entry.mission).collect();
        assert_eq!(entry_missions[..2], [Some(first_ids[0].clone()), Some(first_ids[1].clone())]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_new_database_starts_on_the_current_schema() {
        let path = database_path("new");
        drop(SqliteStore::open(&path).unwrap());
        let database = Connection::open(&path).unwrap();
        let schema_version: i64 = database.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(schema_version, 1);
        assert!(!has_numbered_missions(&database).unwrap());
        let _ = std::fs::remove_file(&path);
    }
}
