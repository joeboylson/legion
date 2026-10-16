//! Splitting a database every deployment of a folder shared into one per
//! deployment. Each deployment's copy is written beside where it goes and
//! renamed into place once whole, and one already in place is left alone,
//! so a split cut short picks up where it stopped. The shared file is then
//! moved aside, not deleted, so going back is a rename.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use legion_store::now_ms;
use rusqlite::Connection;

use crate::SqliteStore;

/// The shared file's name once split, before the time it was split.
const SPLIT_MARK: &str = "split";
/// A deployment's copy while it's being written.
const UNFINISHED_MARK: &str = "splitting";
const SHARED_DATABASE_ALIAS: &str = "shared";

/// Each copy reads the shared database as `shared`, with the deployment as `?1`.
/// Entries keep their IDs, so answers and delivered marks still point at them.
const DEPLOYMENT_COPIES: &[&str] = &[
    "INSERT INTO deployments (id, name, pipeline, started_ms, closed_ms)
     SELECT id, name, pipeline, started_ms, closed_ms FROM shared.deployments WHERE id = ?1",
    "INSERT INTO missions (id, deployment, title, file) SELECT id, deployment, title, file FROM shared.missions WHERE deployment = ?1",
    "INSERT INTO entries (id, deployment, at_ms, mission, from_position, to_position, kind, text, answers)
     SELECT id, deployment, at_ms, mission, from_position, to_position, kind, text, answers FROM shared.entries WHERE deployment = ?1",
    "INSERT INTO delivered_entries (entry) SELECT entry FROM shared.delivered_entries WHERE entry IN (SELECT id FROM shared.entries WHERE deployment = ?1)",
    "INSERT INTO worktrees (mission, path, branch, base, base_commit, is_removed)
     SELECT mission, path, branch, base, base_commit, is_removed FROM shared.worktrees WHERE mission IN (SELECT id FROM shared.missions WHERE deployment = ?1)",
    "INSERT INTO parts (mission, number, brief, path, branch, is_merged)
     SELECT mission, number, brief, path, branch, is_merged FROM shared.parts WHERE mission IN (SELECT id FROM shared.missions WHERE deployment = ?1)",
    "INSERT INTO running_sessions (deployment, position, mission, part, session_id)
     SELECT deployment, position, mission, part, session_id FROM shared.running_sessions WHERE deployment = ?1",
];

/// New entries count on from the last ID the shared log handed out, so no
/// deployment hands out an ID one of its old entries already had.
const CARRY_ENTRY_COUNT: &str = "
DELETE FROM sqlite_sequence WHERE name = 'entries';
INSERT INTO sqlite_sequence (name, seq) SELECT 'entries', seq FROM shared.sqlite_sequence WHERE name = 'entries';";

fn database_error(error: rusqlite::Error) -> String {
    format!("database: splitting by deployment: {error}")
}

fn with_mark(path: &Path, mark: &str) -> PathBuf {
    let mut marked = path.as_os_str().to_owned();
    marked.push(format!(".{mark}"));
    PathBuf::from(marked)
}

fn remove_if_there(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(format!("can't remove {}: {error}", path.display())),
        _ => Ok(()),
    }
}

fn deployment_ids(shared_database: &Path) -> Result<Vec<String>, String> {
    let database = Connection::open(shared_database).map_err(|error| format!("can't open {}: {error}", shared_database.display()))?;
    let mut statement = database.prepare("SELECT id FROM deployments ORDER BY started_ms").map_err(database_error)?;
    let rows = statement.query_map([], |row| row.get(0)).map_err(database_error)?;
    rows.collect::<Result<Vec<String>, _>>().map_err(database_error)
}

fn copy_deployment(shared_database: &Path, deployment_id: &str, destination: &Path) -> Result<(), String> {
    let unfinished = with_mark(destination, UNFINISHED_MARK);
    remove_if_there(&unfinished)?;
    let folder = destination.parent().ok_or_else(|| format!("{} has no folder", destination.display()))?;
    fs::create_dir_all(folder).map_err(|error| format!("can't create {}: {error}", folder.display()))?;
    drop(SqliteStore::open(&unfinished)?);
    let mut database = Connection::open(&unfinished).map_err(|error| format!("can't open {}: {error}", unfinished.display()))?;
    let shared_path = shared_database.to_string_lossy();
    database.execute(&format!("ATTACH DATABASE ?1 AS {SHARED_DATABASE_ALIAS}"), [shared_path.as_ref()]).map_err(database_error)?;
    let transaction = database.transaction().map_err(database_error)?;
    DEPLOYMENT_COPIES
        .iter()
        .try_for_each(|copy| transaction.execute(copy, [deployment_id]).map(|_| ()))
        .map_err(database_error)?;
    transaction.execute_batch(CARRY_ENTRY_COUNT).map_err(database_error)?;
    transaction.commit().map_err(database_error)?;
    database.execute(&format!("DETACH DATABASE {SHARED_DATABASE_ALIAS}"), []).map_err(database_error)?;
    drop(database);
    fs::rename(&unfinished, destination).map_err(|error| format!("can't move {} to {}: {error}", unfinished.display(), destination.display()))
}

/// Splits `shared_database` into one database per deployment, at
/// `destination_for(deployment_id)`, then moves it aside. Returns where it went.
/// A database from before missions had ULIDs is brought up to date first.
pub fn split_by_deployment(shared_database: &Path, destination_for: impl Fn(&str) -> PathBuf) -> Result<PathBuf, String> {
    drop(SqliteStore::open(shared_database)?);
    deployment_ids(shared_database)?
        .iter()
        .map(|deployment_id| (deployment_id, destination_for(deployment_id)))
        .filter(|(_, destination)| !destination.exists())
        .try_for_each(|(deployment_id, destination)| copy_deployment(shared_database, deployment_id, &destination))?;
    let set_aside = with_mark(shared_database, &format!("{SPLIT_MARK}-{}", now_ms()));
    fs::rename(shared_database, &set_aside).map_err(|error| format!("can't move {} to {}: {error}", shared_database.display(), set_aside.display()))?;
    Ok(set_aside)
}

#[cfg(test)]
mod tests {
    use legion_proto::{EntryKind, LogFilter, MissionId, NewEntry};
    use legion_store::Store;

    use super::*;

    /// A folder's database from before the split, with missions still numbered,
    /// so the ULID conversion has to run first. Deployment `a` has entries 1,
    /// 2, 4 and 6, `b` has 3 and 5; IDs were handed out up to 9.
    const SHARED_DATA: &str = "
    CREATE TABLE deployments (id TEXT PRIMARY KEY, name TEXT NOT NULL, pipeline TEXT NOT NULL, started_ms INTEGER NOT NULL, closed_ms INTEGER);
    CREATE TABLE missions (number INTEGER PRIMARY KEY, deployment TEXT NOT NULL REFERENCES deployments(id), title TEXT NOT NULL, file TEXT NOT NULL);
    CREATE TABLE entries (
        id INTEGER PRIMARY KEY AUTOINCREMENT, deployment TEXT NOT NULL REFERENCES deployments(id), at_ms INTEGER NOT NULL, mission INTEGER,
        from_position TEXT NOT NULL, to_position TEXT, kind TEXT NOT NULL, text TEXT NOT NULL, answers INTEGER
    );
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
    );
    INSERT INTO deployments VALUES ('a', 'first', 'feature', 1000, NULL), ('b', 'second', 'bugfix', 2000, 5000);
    INSERT INTO missions VALUES (1, 'a', 'One', '/m/one.md'), (2, 'b', 'Two', '/m/two.md');
    INSERT INTO entries VALUES
        (1, 'a', 3000, 1, 'builder', NULL, 'session_started', 'builder started', NULL),
        (2, 'a', 3100, 1, 'builder', 'human', 'question', 'which way?', NULL),
        (3, 'b', 3200, 2, 'commander', 'planner', 'message', 'plan it', NULL),
        (4, 'a', 3300, 1, 'human', 'builder', 'answer', 'left', 2),
        (5, 'b', 3400, NULL, 'commander', NULL, 'postmortem', 'went fine', NULL),
        (6, 'a', 3500, NULL, 'commander', 'builder', 'message', 'carry on', NULL);
    UPDATE sqlite_sequence SET seq = 9 WHERE name = 'entries';
    INSERT INTO delivered_entries VALUES (3), (4);
    INSERT INTO worktrees VALUES (1, '/wt/one', 'mission/one', 'main', 'abc123', 0), (2, '/wt/two', 'mission/two', 'main', 'def456', 1);
    INSERT INTO parts VALUES (1, 1, 'the half', '/wt/one--part-1', 'mission/one--part-1', 1);
    INSERT INTO running_sessions VALUES ('a', 'builder', 1, 1, 'session-1'), ('b', 'commander', NULL, NULL, 'session-2');";

    fn scratch_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("legion-store-split-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn shared_database_in(folder: &Path) -> PathBuf {
        let path = folder.join("legion.db");
        Connection::open(&path).unwrap().execute_batch(SHARED_DATA).unwrap();
        path
    }

    fn destination_in(folder: &Path) -> impl Fn(&str) -> PathBuf + '_ {
        move |deployment_id| folder.join("deployments").join(deployment_id).join("legion.db")
    }

    fn ids_of(store: &SqliteStore, deployment_id: &str) -> Vec<i64> {
        store.entries(deployment_id, &LogFilter::default()).unwrap().into_iter().map(|entry| entry.id).collect()
    }

    fn only_mission(store: &SqliteStore, deployment_id: &str) -> MissionId {
        let ids = store.mission_ids(deployment_id).unwrap();
        assert_eq!(ids.len(), 1);
        ids[0].clone()
    }

    fn file_names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn each_deployment_gets_its_own_database_with_everything_it_had() {
        let folder = scratch_folder("each");
        let shared = shared_database_in(&folder);
        let set_aside = split_by_deployment(&shared, destination_in(&folder)).unwrap();
        assert!(!shared.exists());
        assert!(set_aside.file_name().unwrap().to_string_lossy().starts_with("legion.db.split-"));
        assert!(set_aside.exists(), "kept for going back by hand");

        let first = SqliteStore::open(&destination_in(&folder)("a")).unwrap();
        let deployments = first.deployments().unwrap();
        assert_eq!(deployments.iter().map(|deployment| (deployment.id.as_str(), deployment.name.as_str())).collect::<Vec<_>>(), [("a", "first")]);
        assert_eq!(ids_of(&first, "a"), [1, 2, 4, 6], "entries keep their IDs");
        let mission = only_mission(&first, "a");
        assert_eq!(first.mission("a", &mission).unwrap().title, "One");
        assert_eq!(first.entry("a", 4).unwrap().unwrap().answers, Some(2), "an answer still points at its question");
        assert_eq!(first.worktree(&mission).unwrap().unwrap().base_commit, "abc123");
        assert_eq!(first.parts(&mission).unwrap().len(), 1);
        assert_eq!(first.running_sessions("a").unwrap().iter().map(|session| session.session_id.as_str()).collect::<Vec<_>>(), ["session-1"]);
        let waiting_for_builder = first.undelivered_entries("a", "builder", None).unwrap();
        assert_eq!(waiting_for_builder.iter().map(|entry| entry.id).collect::<Vec<_>>(), [6], "the delivered answer stays delivered");
        let next = NewEntry { kind: EntryKind::Note, mission: None, to: None, text: "after".into(), answers: None };
        assert_eq!(first.add_entry("a", "builder", &next).unwrap().id, 10, "IDs count on from the shared log's last");

        let second = SqliteStore::open(&destination_in(&folder)("b")).unwrap();
        assert_eq!(second.deployments().unwrap()[0].closed_ms, Some(5000));
        assert_eq!(ids_of(&second, "b"), [3, 5]);
        assert!(second.undelivered_entries("b", "planner", None).unwrap().is_empty());
        assert!(second.worktree(&only_mission(&second, "b")).unwrap().unwrap().is_removed);
        assert!(second.entries("a", &LogFilter::default()).unwrap().is_empty(), "nothing of another deployment's");
        assert_eq!(second.recent_entries_of_kind(EntryKind::Postmortem, 5).unwrap().len(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_split_cut_short_finishes_without_redoing_what_was_done() {
        let folder = scratch_folder("again");
        let shared = shared_database_in(&folder);
        let destination_for = destination_in(&folder);
        drop(SqliteStore::open(&shared).unwrap());
        copy_deployment(&shared, "a", &destination_for("a")).unwrap();
        let done_already = SqliteStore::open(&destination_for("a")).unwrap();
        let written_since = NewEntry { kind: EntryKind::Note, mission: None, to: None, text: "kept".into(), answers: None };
        done_already.add_entry("a", "builder", &written_since).unwrap();
        drop(done_already);
        let half_written = with_mark(&destination_for("b"), UNFINISHED_MARK);
        fs::create_dir_all(half_written.parent().unwrap()).unwrap();
        fs::write(&half_written, "not a database").unwrap();

        split_by_deployment(&shared, &destination_for).unwrap();
        assert_eq!(ids_of(&SqliteStore::open(&destination_for("a")).unwrap(), "a"), [1, 2, 4, 6, 10], "left as it was");
        assert_eq!(ids_of(&SqliteStore::open(&destination_for("b")).unwrap(), "b"), [3, 5]);
        assert_eq!(file_names_in(half_written.parent().unwrap()), ["legion.db"], "the half-written copy is gone");
        fs::remove_dir_all(&folder).unwrap();
    }
}
