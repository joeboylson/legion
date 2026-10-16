//! One SQLite database per folder, in its outside folder: its deployments, its
//! missions and every deployment's log. Log entries are only ever added; the
//! database itself refuses to change or delete one.

use std::path::Path;

use legion_proto::{Entry, EntryKind, LogFilter, Mission, MissionId, NewEntry, Deployment, Part};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::{
    constants::{LEGIOND_STOPPED_REASON, RESTARTED_FRESH_REASON},
    entry_filter::entries_matching,
    mission_status::mission_standing,
    store_migration::{convert_mission_numbers, has_numbered_missions},
};

/// SQL for a session-ended row, aliased `row`, in a query with the
/// parameters of `is_left_by_an_earlier_session`. Rows from before they
/// named their position say it at the start of their text.
fn ends_the_position_for_good(row: &str) -> String {
    format!(
        "{row}.deployment = ?1 AND {row}.kind = ?5
         AND ({row}.to_position = ?3 OR ({row}.to_position IS NULL AND (instr({row}.text, ?3 || '''s session') = 1 OR instr({row}.text, ?3 || ' was idle') = 1)))
         AND instr({row}.text, ?6) = 0 AND instr({row}.text, ?7) = 0"
    )
}

pub struct Store {
    database: Connection,
}

pub struct Worktree {
    pub path: String,
    pub branch: String,
    /// The branch the mission started from, and where it stood then.
    pub base: String,
    pub base_commit: String,
    pub is_removed: bool,
}

/// Kept in the database's `user_version`. 1: missions are named by ULID, not number.
const SCHEMA_VERSION: i64 = 1;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS deployments (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    pipeline TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    closed_ms INTEGER
);
CREATE TABLE IF NOT EXISTS missions (
    id TEXT PRIMARY KEY,
    deployment TEXT NOT NULL REFERENCES deployments(id),
    title TEXT NOT NULL,
    file TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    deployment TEXT NOT NULL REFERENCES deployments(id),
    at_ms INTEGER NOT NULL,
    mission TEXT,
    from_position TEXT NOT NULL,
    to_position TEXT,
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    answers INTEGER
);
CREATE INDEX IF NOT EXISTS entries_by_deployment ON entries(deployment, id);
CREATE TRIGGER IF NOT EXISTS entries_never_change BEFORE UPDATE ON entries
    BEGIN SELECT RAISE(ABORT, 'deployment log entries never change'); END;
-- A log only goes as a whole, with its deployment, once that's closed.
DROP TRIGGER IF EXISTS entries_never_removed;
CREATE TRIGGER IF NOT EXISTS entries_removed_only_when_closed BEFORE DELETE ON entries
    WHEN (SELECT closed_ms FROM deployments WHERE id = OLD.deployment) IS NULL
    BEGIN SELECT RAISE(ABORT, 'deployment log entries are only removed with their closed deployment'); END;
-- Which entries have been handed to a session. Not part of the log.
CREATE TABLE IF NOT EXISTS delivered_entries (entry INTEGER PRIMARY KEY);
-- Each mission's own checkout of the repo, on its own branch.
CREATE TABLE IF NOT EXISTS worktrees (
    mission TEXT PRIMARY KEY REFERENCES missions(id),
    path TEXT NOT NULL,
    branch TEXT NOT NULL,
    base TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    is_removed INTEGER NOT NULL DEFAULT 0
);
-- The parts a mission's step was split into, each in its own checkout.
CREATE TABLE IF NOT EXISTS parts (
    mission TEXT NOT NULL REFERENCES missions(id),
    number INTEGER NOT NULL,
    brief TEXT NOT NULL,
    path TEXT NOT NULL,
    branch TEXT NOT NULL,
    is_merged INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (mission, number)
);
-- The sessions running now, so they come back under the same names after
-- legiond restarts. Not part of the log.
CREATE TABLE IF NOT EXISTS running_sessions (
    deployment TEXT NOT NULL,
    position TEXT NOT NULL,
    mission TEXT,
    part INTEGER,
    session_id TEXT NOT NULL,
    PRIMARY KEY (deployment, position)
);
";

/// A part of a split mission, with where it's worked.
pub struct PartCheckout {
    pub part: Part,
    pub path: String,
    pub branch: String,
}

/// A session as it was started, kept until it ends.
#[derive(Clone, Debug, PartialEq)]
pub struct RunningSession {
    pub deployment: String,
    pub position: String,
    pub mission: Option<MissionId>,
    pub part: Option<u32>,
    pub session_id: String,
}

const ENTRY_COLUMNS: &str = "id, deployment, at_ms, mission, from_position, to_position, kind, text, answers";

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

fn database_error(error: rusqlite::Error) -> String {
    format!("database: {error}")
}

fn entry_from_row(row: &Row) -> rusqlite::Result<Entry> {
    let kind_name: String = row.get(6)?;
    let kind = EntryKind::parse(&kind_name).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, format!("unknown entry kind {kind_name}").into())
    })?;
    Ok(Entry {
        id: row.get(0)?,
        deployment: row.get(1)?,
        at_ms: row.get(2)?,
        mission: row.get::<_, Option<String>>(3)?.map(MissionId::new),
        from: row.get(4)?,
        to: row.get(5)?,
        kind,
        text: row.get(7)?,
        answers: row.get(8)?,
    })
}

fn deployment_from_row(row: &Row) -> rusqlite::Result<Deployment> {
    Ok(Deployment {
        id: row.get(0)?,
        name: row.get(1)?,
        folder: String::new(),
        pipeline: row.get(2)?,
        started_ms: row.get(3)?,
        closed_ms: row.get(4)?,
    })
}

fn part_from_row(row: &Row) -> rusqlite::Result<PartCheckout> {
    Ok(PartCheckout {
        part: Part { mission: MissionId::new(row.get(0)?), number: row.get(1)?, brief: row.get(2)?, is_merged: row.get::<_, i64>(5)? != 0 },
        path: row.get(3)?,
        branch: row.get(4)?,
    })
}

fn running_session_from_row(row: &Row) -> rusqlite::Result<RunningSession> {
    Ok(RunningSession {
        deployment: row.get(0)?,
        position: row.get(1)?,
        mission: row.get::<_, Option<String>>(2)?.map(MissionId::new),
        part: row.get(3)?,
        session_id: row.get(4)?,
    })
}

fn worktree_from_row(row: &Row) -> rusqlite::Result<Worktree> {
    Ok(Worktree {
        path: row.get(0)?,
        branch: row.get(1)?,
        base: row.get(2)?,
        base_commit: row.get(3)?,
        is_removed: row.get::<_, i64>(4)? != 0,
    })
}

impl Store {
    /// Brings a database from before missions had ULIDs up to date first,
    /// all at once, so it's never left half converted.
    pub fn open(path: &Path) -> Result<Store, String> {
        let mut database = Connection::open(path).map_err(|error| format!("can't open {}: {error}", path.display()))?;
        let transaction = database.transaction().map_err(database_error)?;
        let schema_version: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(database_error)?;
        let is_out_of_date = schema_version < SCHEMA_VERSION;
        if is_out_of_date && has_numbered_missions(&transaction)? {
            convert_mission_numbers(&transaction)?;
        }
        transaction.execute_batch(SCHEMA).map_err(database_error)?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(database_error)?;
        transaction.commit().map_err(database_error)?;
        Ok(Store { database })
    }

    fn query_all<T>(&self, sql: &str, parameters: impl rusqlite::Params, read_row: fn(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>, String> {
        let mut statement = self.database.prepare(sql).map_err(database_error)?;
        let rows = statement.query_map(parameters, read_row).map_err(database_error)?;
        rows.collect::<Result<Vec<T>, _>>().map_err(database_error)
    }

    fn execute(&self, sql: &str, parameters: impl rusqlite::Params) -> Result<(), String> {
        self.database.execute(sql, parameters).map(|_| ()).map_err(database_error)
    }

    pub fn deployments(&self) -> Result<Vec<Deployment>, String> {
        self.query_all("SELECT id, name, pipeline, started_ms, closed_ms FROM deployments ORDER BY started_ms", [], deployment_from_row)
    }

    pub fn add_deployment(&self, deployment: &Deployment) -> Result<(), String> {
        self.execute(
            "INSERT INTO deployments (id, name, pipeline, started_ms) VALUES (?1, ?2, ?3, ?4)",
            params![deployment.id, deployment.name, deployment.pipeline, deployment.started_ms],
        )
    }

    pub fn rename_deployment(&self, deployment_id: &str, name: &str) -> Result<(), String> {
        self.execute("UPDATE deployments SET name = ?2 WHERE id = ?1", params![deployment_id, name])
    }

    pub fn set_deployment_pipeline(&self, deployment_id: &str, pipeline: &str) -> Result<(), String> {
        self.execute("UPDATE deployments SET pipeline = ?2 WHERE id = ?1", params![deployment_id, pipeline])
    }

    pub fn reopen_deployment(&self, deployment_id: &str) -> Result<(), String> {
        self.execute("UPDATE deployments SET closed_ms = NULL WHERE id = ?1", params![deployment_id])
    }

    /// Removes a deployment and everything recorded about it, at once.
    pub fn delete_deployment(&self, deployment_id: &str) -> Result<(), String> {
        let transaction = self.database.unchecked_transaction().map_err(database_error)?;
        [
            "DELETE FROM parts WHERE mission IN (SELECT id FROM missions WHERE deployment = ?1)",
            "DELETE FROM worktrees WHERE mission IN (SELECT id FROM missions WHERE deployment = ?1)",
            "DELETE FROM delivered_entries WHERE entry IN (SELECT id FROM entries WHERE deployment = ?1)",
            "DELETE FROM entries WHERE deployment = ?1",
            "DELETE FROM missions WHERE deployment = ?1",
            "DELETE FROM running_sessions WHERE deployment = ?1",
            "DELETE FROM deployments WHERE id = ?1",
        ]
        .iter()
        .try_for_each(|sql| transaction.execute(sql, params![deployment_id]).map(|_| ()))
        .map_err(database_error)?;
        transaction.commit().map_err(database_error)
    }

    pub fn close_deployment(&self, deployment_id: &str, closed_ms: i64) -> Result<(), String> {
        self.execute("UPDATE deployments SET closed_ms = ?2 WHERE id = ?1", params![deployment_id, closed_ms])
    }

    pub fn add_mission(&self, mission: &MissionId, deployment_id: &str, title: &str, file: &str) -> Result<(), String> {
        self.execute("INSERT INTO missions (id, deployment, title, file) VALUES (?1, ?2, ?3, ?4)", params![mission.as_str(), deployment_id, title, file])
    }

    /// A deployment's mission IDs, oldest first, without working out where each stands.
    pub fn mission_ids(&self, deployment_id: &str) -> Result<Vec<MissionId>, String> {
        self.query_all("SELECT id FROM missions WHERE deployment = ?1 ORDER BY id", [deployment_id], |row| Ok(MissionId::new(row.get(0)?)))
    }

    /// A deployment's missions, each with where it stands from its entries.
    pub fn missions(&self, deployment_id: &str) -> Result<Vec<Mission>, String> {
        let deployment_entries = self.all_entries(deployment_id)?;
        let rows = self.query_all(
            "SELECT id, title, file FROM missions WHERE deployment = ?1 ORDER BY id",
            [deployment_id],
            |row| Ok((MissionId::new(row.get(0)?), row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
        )?;
        Ok(rows
            .into_iter()
            .map(|(id, title, file)| {
                let mission_entries: Vec<Entry> = deployment_entries.iter().filter(|entry| entry.mission.as_ref() == Some(&id)).cloned().collect();
                let standing = mission_standing(&mission_entries);
                Mission { id, deployment: deployment_id.to_string(), title, file, status: standing.status, holder: standing.holder }
            })
            .collect())
    }

    pub fn mission(&self, deployment_id: &str, mission_id: &MissionId) -> Result<Mission, String> {
        self.missions(deployment_id)?
            .into_iter()
            .find(|mission| &mission.id == mission_id)
            .ok_or_else(|| format!("this deployment has no mission {}", mission_id.tail()))
    }

    pub fn add_entry(&self, deployment_id: &str, author: &str, entry: &NewEntry) -> Result<Entry, String> {
        self.execute(
            "INSERT INTO entries (deployment, at_ms, mission, from_position, to_position, kind, text, answers)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![deployment_id, now_ms(), entry.mission, author, entry.to, entry.kind.as_str(), entry.text, entry.answers],
        )?;
        let new_id = self.database.last_insert_rowid();
        self.database
            .query_row(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE id = ?1"), [new_id], entry_from_row)
            .map_err(database_error)
    }

    pub fn entry(&self, deployment_id: &str, entry_id: i64) -> Result<Option<Entry>, String> {
        self.database
            .query_row(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE id = ?1 AND deployment = ?2"), params![entry_id, deployment_id], entry_from_row)
            .optional()
            .map_err(database_error)
    }

    /// The newest entries of a kind across every deployment in the folder,
    /// oldest first: what earlier runs left for later ones.
    pub fn recent_entries_of_kind(&self, kind: EntryKind, count: usize) -> Result<Vec<Entry>, String> {
        let newest_first = self.query_all(
            &format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE kind = ?1 ORDER BY id DESC LIMIT ?2"),
            params![kind.as_str(), count as i64],
            entry_from_row,
        )?;
        Ok(newest_first.into_iter().rev().collect())
    }

    fn all_entries(&self, deployment_id: &str) -> Result<Vec<Entry>, String> {
        self.query_all(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE deployment = ?1 ORDER BY id"), [deployment_id], entry_from_row)
    }

    pub fn entries(&self, deployment_id: &str, filter: &LogFilter) -> Result<Vec<Entry>, String> {
        Ok(entries_matching(self.all_entries(deployment_id)?, filter))
    }

    /// Entries addressed to a position that no session has been handed yet,
    /// for the session on `mission` (none for a session on no mission). Left
    /// out: another mission's entries, a pause note a resume replaced, and,
    /// for a session on a mission, what an earlier session of the position
    /// left behind. Entries posted while the position had no session wait
    /// for the next one.
    pub fn undelivered_entries(&self, deployment_id: &str, position: &str, mission: Option<&MissionId>) -> Result<Vec<Entry>, String> {
        let addressed = self.query_all(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM entries
                 WHERE deployment = ?1 AND to_position = ?2 AND id NOT IN (SELECT entry FROM delivered_entries) ORDER BY id"
            ),
            [deployment_id, position],
            entry_from_row,
        )?;
        let mut kept = Vec::new();
        for entry in addressed.into_iter().filter(|entry| entry.kind.is_delivered()) {
            if !self.is_stale(&entry, position, mission)? {
                kept.push(entry);
            }
        }
        Ok(kept)
    }

    fn is_stale(&self, entry: &Entry, position: &str, mission: Option<&MissionId>) -> Result<bool, String> {
        let is_another_missions = mission.is_some_and(|own| entry.mission.as_ref().is_some_and(|other| other != own));
        if is_another_missions {
            return Ok(true);
        }
        if entry.kind == EntryKind::Paused && self.is_resumed_since(entry)? {
            return Ok(true);
        }
        match mission {
            Some(_) => self.is_left_by_an_earlier_session(entry, position),
            None => Ok(false),
        }
    }

    fn is_resumed_since(&self, entry: &Entry) -> Result<bool, String> {
        self.database
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM entries WHERE deployment = ?1 AND id > ?2 AND mission IS ?3 AND kind = ?4)",
                params![entry.deployment, entry.id, entry.mission.as_ref().map(MissionId::as_str), EntryKind::Resumed.as_str()],
                |row| row.get(0),
            )
            .map_err(database_error)
    }

    /// Posted while an earlier session of the position was running, and the
    /// position has since had a session end for good and a newer one start.
    /// A handover restart and a legiond restart end a session without ending
    /// the position's work, so what it hadn't taken goes on to the next.
    fn is_left_by_an_earlier_session(&self, entry: &Entry, position: &str) -> Result<bool, String> {
        let ending = ends_the_position_for_good("ended");
        self.database
            .query_row(
                &format!(
                    "SELECT EXISTS (
                         SELECT 1 FROM entries started WHERE started.deployment = ?1 AND started.kind = ?4 AND started.from_position = ?3 AND started.id < ?2
                           AND NOT EXISTS (SELECT 1 FROM entries ended WHERE {ending} AND ended.id > started.id AND ended.id < ?2))
                     AND EXISTS (
                         SELECT 1 FROM entries ended WHERE {ending} AND ended.id > ?2
                           AND EXISTS (SELECT 1 FROM entries newer WHERE newer.deployment = ?1 AND newer.kind = ?4 AND newer.from_position = ?3 AND newer.id > ended.id))"
                ),
                params![
                    entry.deployment,
                    entry.id,
                    position,
                    EntryKind::SessionStarted.as_str(),
                    EntryKind::SessionEnded.as_str(),
                    format!("({RESTARTED_FRESH_REASON})"),
                    format!("({LEGIOND_STOPPED_REASON})")
                ],
                |row| row.get(0),
            )
            .map_err(database_error)
    }

    pub fn mark_delivered(&self, entry_ids: &[i64]) -> Result<(), String> {
        entry_ids
            .iter()
            .try_for_each(|entry_id| self.execute("INSERT OR IGNORE INTO delivered_entries (entry) VALUES (?1)", [entry_id]))
    }

    /// Puts entries back among those not yet delivered, so the next session at their position gets them.
    pub fn mark_undelivered(&self, entry_ids: &[i64]) -> Result<(), String> {
        entry_ids.iter().try_for_each(|entry_id| self.execute("DELETE FROM delivered_entries WHERE entry = ?1", [entry_id]))
    }

    pub fn worktree(&self, mission: &MissionId) -> Result<Option<Worktree>, String> {
        self.database
            .query_row(
                "SELECT path, branch, base, base_commit, is_removed FROM worktrees WHERE mission = ?1",
                [mission.as_str()],
                worktree_from_row,
            )
            .optional()
            .map_err(database_error)
    }

    pub fn add_worktree(&self, mission: &MissionId, worktree: &Worktree) -> Result<(), String> {
        self.execute(
            "INSERT INTO worktrees (mission, path, branch, base, base_commit) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![mission.as_str(), worktree.path, worktree.branch, worktree.base, worktree.base_commit],
        )
    }

    pub fn mark_worktree_removed(&self, mission: &MissionId) -> Result<(), String> {
        self.execute("UPDATE worktrees SET is_removed = 1 WHERE mission = ?1", [mission.as_str()])
    }

    pub fn add_part(&self, checkout: &PartCheckout) -> Result<(), String> {
        let part = &checkout.part;
        self.execute(
            "INSERT INTO parts (mission, number, brief, path, branch) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![part.mission.as_str(), part.number, part.brief, checkout.path, checkout.branch],
        )
    }

    /// A mission's parts, by number.
    pub fn parts(&self, mission: &MissionId) -> Result<Vec<PartCheckout>, String> {
        let mut statement = self
            .database
            .prepare("SELECT mission, number, brief, path, branch, is_merged FROM parts WHERE mission = ?1 ORDER BY number")
            .map_err(database_error)?;
        let rows = statement.query_map([mission.as_str()], part_from_row).map_err(database_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(database_error)
    }

    pub fn mark_part_merged(&self, mission: &MissionId, number: u32) -> Result<(), String> {
        self.execute("UPDATE parts SET is_merged = 1 WHERE mission = ?1 AND number = ?2", params![mission.as_str(), number])
    }

    /// A new session in a position replaces whatever was recorded there.
    pub fn record_running_session(&self, session: &RunningSession) -> Result<(), String> {
        self.execute(
            "INSERT OR REPLACE INTO running_sessions (deployment, position, mission, part, session_id) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session.deployment, session.position, session.mission.as_ref().map(MissionId::as_str), session.part, session.session_id],
        )
    }

    pub fn forget_running_session(&self, session_id: &str) -> Result<(), String> {
        self.execute("DELETE FROM running_sessions WHERE session_id = ?1", [session_id])
    }

    pub fn forget_running_sessions(&self, deployment_id: &str) -> Result<(), String> {
        self.execute("DELETE FROM running_sessions WHERE deployment = ?1", [deployment_id])
    }

    pub fn running_sessions(&self, deployment_id: &str) -> Result<Vec<RunningSession>, String> {
        self.query_all(
            "SELECT deployment, position, mission, part, session_id FROM running_sessions WHERE deployment = ?1 ORDER BY position",
            [deployment_id],
            running_session_from_row,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{constants::STOPPED_ON_REQUEST_REASON, ids::test_mission_id, session_lifecycle::ended_text};

    #[test]
    fn parts_are_kept_by_mission_and_marked_merged() {
        let store = store_with_deployment();
        store.add_mission(&test_mission_id(3), "r", "Pages", "/m/3.md").unwrap();
        let checkout = |number: u32| PartCheckout {
            part: Part { mission: test_mission_id(3), number, brief: format!("part {number}"), is_merged: false },
            path: format!("/wt/3-part-{number}"),
            branch: format!("mission/3--part-{number}"),
        };
        store.add_part(&checkout(2)).unwrap();
        store.add_part(&checkout(1)).unwrap();
        store.mark_part_merged(&test_mission_id(3), 2).unwrap();
        let parts: Vec<(u32, bool)> = store.parts(&test_mission_id(3)).unwrap().into_iter().map(|checkout| (checkout.part.number, checkout.part.is_merged)).collect();
        assert_eq!(parts, [(1, false), (2, true)]);
    }

    #[test]
    fn deleting_a_deployment_leaves_the_others() {
        let store = store_with_deployment();
        let other = Deployment { id: "o".into(), name: "other".into(), folder: String::new(), pipeline: "feature".into(), started_ms: 2, closed_ms: None };
        store.add_deployment(&other).unwrap();
        store.add_mission(&test_mission_id(1), "r", "Gone", "/m/1.md").unwrap();
        store.add_mission(&test_mission_id(2), "o", "Kept", "/m/2.md").unwrap();
        store.add_entry("r", "admin", &note("gone")).unwrap();
        store.add_entry("o", "admin", &note("kept")).unwrap();
        assert!(store.delete_deployment("r").is_err(), "an open deployment's log stays");
        assert_eq!(store.missions("r").unwrap().len(), 1, "and nothing else went either");
        store.close_deployment("r", 5).unwrap();
        store.delete_deployment("r").unwrap();
        assert_eq!(store.deployments().unwrap().iter().map(|deployment| deployment.id.as_str()).collect::<Vec<_>>(), vec!["o"]);
        assert!(store.missions("r").unwrap().is_empty());
        assert_eq!(store.missions("o").unwrap().len(), 1);
        assert_eq!(store.entries("o", &LogFilter::default()).unwrap().len(), 1);
        assert!(store.entries("r", &LogFilter::default()).unwrap().is_empty());
    }

    fn store_with_deployment() -> Store {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let deployment = Deployment { id: "r".into(), name: "feature".into(), folder: String::new(), pipeline: "feature".into(), started_ms: 1, closed_ms: None };
        store.add_deployment(&deployment).unwrap();
        store
    }

    fn note(text: &str) -> NewEntry {
        NewEntry { kind: EntryKind::Note, mission: None, to: None, text: text.into(), answers: None }
    }

    #[test]
    fn entries_come_back_in_order() {
        let store = store_with_deployment();
        store.add_entry("r", "builder", &note("one")).unwrap();
        store.add_entry("r", "builder", &note("two")).unwrap();
        let texts: Vec<String> = store.entries("r", &LogFilter::default()).unwrap().into_iter().map(|entry| entry.text).collect();
        assert_eq!(texts, vec!["one", "two"]);
    }

    #[test]
    fn entries_never_change_or_go() {
        let store = store_with_deployment();
        store.add_entry("r", "builder", &note("one")).unwrap();
        assert!(store.execute("UPDATE entries SET text = 'x'", []).is_err());
        assert!(store.execute("DELETE FROM entries", []).is_err());
    }

    #[test]
    fn delivery_happens_once() {
        let store = store_with_deployment();
        let message = NewEntry { kind: EntryKind::Message, to: Some("reviewer".into()), ..note("look") };
        let added = store.add_entry("r", "builder", &message).unwrap();
        store.add_entry("r", "builder", &NewEntry { to: Some("reviewer".into()), ..note("not delivered") }).unwrap();
        assert_eq!(store.undelivered_entries("r", "reviewer", None).unwrap().len(), 1);
        store.mark_delivered(&[added.id]).unwrap();
        assert!(store.undelivered_entries("r", "reviewer", None).unwrap().is_empty());
    }

    fn post(store: &Store, from: &str, kind: EntryKind, mission_seed: Option<u32>, to: Option<&str>) -> Entry {
        let mission = mission_seed.map(|seed| test_mission_id(seed).into());
        store.add_entry("r", from, &NewEntry { kind, mission, to: to.map(String::from), ..note("n") }).unwrap()
    }

    fn start(store: &Store, position: &str, mission_seed: u32) {
        post(store, position, EntryKind::SessionStarted, Some(mission_seed), None);
    }

    fn end(store: &Store, position: &str, mission_seed: u32) {
        post(store, "legion", EntryKind::SessionEnded, Some(mission_seed), Some(position));
    }

    fn end_because(store: &Store, position: &str, mission_seed: u32, reason: &str) {
        let ended = NewEntry { kind: EntryKind::SessionEnded, mission: Some(test_mission_id(mission_seed).into()), to: Some(position.into()), ..note(&ended_text(position, Some(reason), "")) };
        store.add_entry("r", "legion", &ended).unwrap();
    }

    fn ids_of(entries: Vec<Entry>) -> Vec<i64> {
        entries.into_iter().map(|entry| entry.id).collect()
    }

    fn waiting(store: &Store, position: &str, mission_seed: Option<u32>) -> Vec<i64> {
        ids_of(store.undelivered_entries("r", position, mission_seed.map(test_mission_id).as_ref()).unwrap())
    }

    // Claude's add-on and OpenCode's push both read through `undelivered_entries`.
    #[test]
    fn a_pause_note_reaches_only_the_session_that_held_the_mission() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        start(&store, "shipper-2", 58);
        let for_57 = post(&store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
        let for_58 = post(&store, "commander", EntryKind::Paused, Some(58), Some("shipper-2"));
        assert_eq!(waiting(&store, "shipper", Some(57)), vec![for_57.id]);
        assert_eq!(waiting(&store, "shipper-2", Some(58)), vec![for_58.id]);
        assert!(waiting(&store, "shipper-2", Some(57)).is_empty(), "another mission's note");
    }

    #[test]
    fn a_resume_replaces_only_its_own_missions_pause_note() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        start(&store, "shipper-2", 58);
        post(&store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
        let for_58 = post(&store, "commander", EntryKind::Paused, Some(58), Some("shipper-2"));
        post(&store, "human", EntryKind::Resumed, Some(57), Some("commander"));
        assert!(waiting(&store, "shipper", Some(57)).is_empty());
        assert_eq!(waiting(&store, "shipper-2", Some(58)), vec![for_58.id]);
    }

    #[test]
    fn a_fresh_session_after_a_stop_and_resume_gets_no_old_pause_note() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        start(&store, "shipper-2", 58);
        post(&store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
        post(&store, "commander", EntryKind::Paused, Some(58), Some("shipper-2"));
        end(&store, "shipper", 57);
        end(&store, "shipper-2", 58);
        post(&store, "human", EntryKind::Resumed, Some(57), Some("commander"));
        start(&store, "shipper", 57);
        start(&store, "shipper-2", 58);
        assert!(waiting(&store, "shipper", Some(57)).is_empty());
        assert!(waiting(&store, "shipper-2", Some(58)).is_empty(), "started fresh after the pause, with no resume of 58");
        assert!(waiting(&store, "shipper", Some(58)).is_empty());
    }

    #[test]
    fn a_session_on_no_mission_gets_every_pause_note_sent_to_it() {
        let store = store_with_deployment();
        let unheld = post(&store, "human", EntryKind::Paused, Some(57), Some("commander"));
        assert_eq!(waiting(&store, "commander", None), vec![unheld.id]);
    }

    #[test]
    fn a_session_on_a_mission_gets_no_entry_tagged_with_another() {
        let store = store_with_deployment();
        start(&store, "shipper-2", 58);
        let answer = post(&store, "human", EntryKind::Answer, Some(59), Some("shipper-2"));
        let own = post(&store, "human", EntryKind::Message, Some(58), Some("shipper-2"));
        let untagged = store.add_entry("r", "human", &NewEntry { kind: EntryKind::Message, to: Some("shipper-2".into()), ..note("n") }).unwrap();
        assert_eq!(waiting(&store, "shipper-2", Some(58)), vec![own.id, untagged.id]);
        assert_eq!(waiting(&store, "shipper-2", Some(59)), vec![answer.id, untagged.id]);
    }

    #[test]
    fn a_fresh_session_gets_nothing_an_earlier_one_left_but_what_came_while_none_ran() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        post(&store, "commander", EntryKind::Message, Some(57), Some("shipper"));
        end(&store, "shipper", 57);
        let sent_between = post(&store, "commander", EntryKind::Message, Some(57), Some("shipper"));
        start(&store, "shipper", 57);
        let for_now = post(&store, "commander", EntryKind::Message, Some(57), Some("shipper"));
        assert_eq!(waiting(&store, "shipper", Some(57)), vec![sent_between.id, for_now.id]);
    }

    #[test]
    fn a_fresh_session_on_another_mission_gets_nothing_the_position_left_behind() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        store.add_entry("r", "commander", &NewEntry { kind: EntryKind::Message, to: Some("shipper".into()), ..note("n") }).unwrap();
        end(&store, "shipper", 57);
        start(&store, "shipper", 58);
        assert!(waiting(&store, "shipper", Some(58)).is_empty());
    }

    #[test]
    fn an_end_logged_before_ends_named_their_position_still_counts() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        let on_57 = Some(String::from(test_mission_id(57)));
        store.add_entry("r", "legion", &NewEntry { kind: EntryKind::SessionEnded, mission: on_57.clone(), to: None, ..note("shipper's session stopped (stopped on request)") }).unwrap();
        store.add_entry("r", "legion", &NewEntry { kind: EntryKind::SessionEnded, mission: on_57, to: None, ..note("shipper-2's session ended (exit status 1)") }).unwrap();
        let sent_while_idle = post(&store, "commander", EntryKind::Message, Some(58), Some("shipper"));
        start(&store, "shipper", 58);
        assert_eq!(waiting(&store, "shipper", Some(58)), vec![sent_while_idle.id]);
    }

    #[test]
    fn a_handover_restart_carries_over_what_the_old_session_had_not_taken() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        let pause = post(&store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
        end_because(&store, "shipper", 57, RESTARTED_FRESH_REASON);
        start(&store, "shipper", 57);
        assert_eq!(waiting(&store, "shipper", Some(57)), vec![pause.id]);
        end_because(&store, "shipper", 57, STOPPED_ON_REQUEST_REASON);
        start(&store, "shipper", 57);
        assert!(waiting(&store, "shipper", Some(57)).is_empty(), "a stop after the handover still leaves it behind");
    }

    #[test]
    fn a_legiond_restart_carries_over_what_the_cut_off_session_had_not_taken() {
        let store = store_with_deployment();
        start(&store, "shipper", 57);
        let pause = post(&store, "commander", EntryKind::Paused, Some(57), Some("shipper"));
        end_because(&store, "shipper", 57, LEGIOND_STOPPED_REASON);
        start(&store, "shipper", 57);
        assert_eq!(waiting(&store, "shipper", Some(57)), vec![pause.id]);
    }

    #[test]
    fn a_message_sent_before_the_first_session_starts_is_kept() {
        let store = store_with_deployment();
        let message = post(&store, "commander", EntryKind::Message, Some(57), Some("shipper"));
        start(&store, "shipper", 57);
        assert_eq!(waiting(&store, "shipper", Some(57)), vec![message.id]);
    }

    #[test]
    fn missions_are_tracked_by_id_in_the_order_they_were_made() {
        let store = store_with_deployment();
        store.add_mission(&test_mission_id(2), "r", "Then this", "/m/2.md").unwrap();
        store.add_mission(&test_mission_id(1), "r", "Do it", "/m/1.md").unwrap();
        let started = NewEntry { kind: EntryKind::SessionStarted, mission: Some(test_mission_id(1).into()), ..note("go") };
        store.add_entry("r", "builder", &started).unwrap();
        let mission = store.mission("r", &test_mission_id(1)).unwrap();
        assert_eq!(mission.holder.as_deref(), Some("builder"));
        assert!(store.mission("r", &test_mission_id(9)).is_err());
        assert_eq!(store.mission_ids("r").unwrap(), [test_mission_id(1), test_mission_id(2)]);
    }

    fn running(position: &str, session_id: &str) -> RunningSession {
        RunningSession { deployment: "r".into(), position: position.into(), mission: Some(test_mission_id(2)), part: None, session_id: session_id.into() }
    }

    #[test]
    fn a_running_session_is_kept_until_it_ends() {
        let store = store_with_deployment();
        store.record_running_session(&running("builder-2", "a")).unwrap();
        store.record_running_session(&running("planner", "b")).unwrap();
        assert_eq!(store.running_sessions("r").unwrap(), [running("builder-2", "a"), running("planner", "b")]);
        store.forget_running_session("a").unwrap();
        assert_eq!(store.running_sessions("r").unwrap(), [running("planner", "b")]);
        store.forget_running_sessions("r").unwrap();
        assert!(store.running_sessions("r").unwrap().is_empty());
    }

    #[test]
    fn a_new_session_in_a_position_replaces_the_old_one() {
        let store = store_with_deployment();
        store.record_running_session(&running("builder", "old")).unwrap();
        store.record_running_session(&running("builder", "new")).unwrap();
        // The old session's end comes later and must not forget the new one.
        store.forget_running_session("old").unwrap();
        assert_eq!(store.running_sessions("r").unwrap(), [running("builder", "new")]);
    }

    #[test]
    fn recent_postmortems_come_from_every_deployment_in_the_folder() {
        let store = store_with_deployment();
        let later = Deployment { id: "s".into(), name: "next".into(), folder: String::new(), pipeline: "feature".into(), started_ms: 2, closed_ms: None };
        store.add_deployment(&later).unwrap();
        let postmortem = |text: &str| NewEntry { kind: EntryKind::Postmortem, ..note(text) };
        store.add_entry("r", "commander", &postmortem("one")).unwrap();
        store.add_entry("s", "strategist", &postmortem("two")).unwrap();
        store.add_entry("s", "builder", &note("not a postmortem")).unwrap();
        store.add_entry("s", "commander", &postmortem("three")).unwrap();
        let texts: Vec<String> = store.recent_entries_of_kind(EntryKind::Postmortem, 2).unwrap().into_iter().map(|entry| entry.text).collect();
        assert_eq!(texts, ["two", "three"]);
    }

    #[test]
    fn closing_a_deployment_is_remembered() {
        let store = store_with_deployment();
        store.close_deployment("r", 42).unwrap();
        assert_eq!(store.deployments().unwrap()[0].closed_ms, Some(42));
    }
}
