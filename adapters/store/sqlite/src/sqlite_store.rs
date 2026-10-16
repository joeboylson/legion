//! A store in one SQLite file: its deployments, their missions and their logs.

use std::path::Path;

use legion_proto::{Deployment, Entry, EntryKind, Envelope, Judgment, MissionId, NewEntry, Part};
use legion_store::{
    decision_columns, decision_record, envelope_columns, now_ms, DecisionColumns, DecisionRecord, StoredDecision, recorded_envelope, EnvelopeColumns, MissionRecord, PartCheckout, ReaderPlace, RecordDay, RecordedEnvelope, RunningSession, Store, Worktree,
    LEGIOND_STOPPED_REASON, MILLISECONDS_PER_DAY, RESTARTED_FRESH_REASON,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use ulid::Ulid;

use crate::{
    schema::{SCHEMA, SCHEMA_VERSION},
    store_migration::{convert_mission_numbers, has_numbered_missions},
};

const ENTRY_COLUMNS: &str = "id, deployment, at_ms, mission, from_position, to_position, kind, text, answers";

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

pub struct SqliteStore {
    database: Connection,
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

fn recorded_envelope_from_row(row: &Row) -> rusqlite::Result<RecordedEnvelope> {
    let json_text: String = row.get(1)?;
    let unreadable = |problem: String| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, problem.into());
    let json = serde_json::from_str(&json_text).map_err(|error| unreadable(error.to_string()))?;
    recorded_envelope(row.get(0)?, json).map_err(unreadable)
}

const DECISION_COLUMNS: &str = "id, at_ms, deployment, mission, decision, reason, evidence, judged_at_ms";

fn decision_from_row(row: &Row) -> rusqlite::Result<DecisionRecord> {
    let unreadable = |problem: String| rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, problem.into());
    let decision_text: String = row.get(4)?;
    let decision = serde_json::from_str(&decision_text).map_err(|error| unreadable(error.to_string()))?;
    let stored = StoredDecision {
        id: row.get(0)?,
        at_ms: row.get(1)?,
        deployment: row.get(2)?,
        mission: row.get(3)?,
        decision,
        reason: row.get(5)?,
        evidence: row.get(6)?,
        judged_at_ms: row.get(7)?,
    };
    decision_record(stored).map_err(unreadable)
}

fn record_day_from_row(row: &Row) -> rusqlite::Result<RecordDay> {
    Ok(RecordDay { day: row.get(0)?, last_sequence: row.get(1)?, byte_count: row.get(2)? })
}

fn reader_place_from_row(row: &Row) -> rusqlite::Result<ReaderPlace> {
    Ok(ReaderPlace { reader: row.get(0)?, sequence: row.get(1)?, has_fallen_behind: row.get::<_, i64>(2)? != 0 })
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

fn mission_record_from_row(row: &Row) -> rusqlite::Result<MissionRecord> {
    Ok(MissionRecord { id: MissionId::new(row.get(0)?), title: row.get(1)?, file: row.get(2)? })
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

impl SqliteStore {
    /// Brings a database from before missions had ULIDs up to date first,
    /// all at once, so it's never left half converted.
    pub fn open(path: &Path) -> Result<SqliteStore, String> {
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
        Ok(SqliteStore { database })
    }

    fn query_all<T>(&self, sql: &str, parameters: impl rusqlite::Params, read_row: fn(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>, String> {
        let mut statement = self.database.prepare(sql).map_err(database_error)?;
        let rows = statement.query_map(parameters, read_row).map_err(database_error)?;
        rows.collect::<Result<Vec<T>, _>>().map_err(database_error)
    }

    fn execute(&self, sql: &str, parameters: impl rusqlite::Params) -> Result<(), String> {
        self.database.execute(sql, parameters).map(|_| ()).map_err(database_error)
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
}

impl Store for SqliteStore {
    fn deployments(&self) -> Result<Vec<Deployment>, String> {
        self.query_all("SELECT id, name, pipeline, started_ms, closed_ms FROM deployments ORDER BY started_ms", [], deployment_from_row)
    }

    fn add_deployment(&self, deployment: &Deployment) -> Result<(), String> {
        self.execute(
            "INSERT INTO deployments (id, name, pipeline, started_ms) VALUES (?1, ?2, ?3, ?4)",
            params![deployment.id, deployment.name, deployment.pipeline, deployment.started_ms],
        )
    }

    fn rename_deployment(&self, deployment_id: &str, name: &str) -> Result<(), String> {
        self.execute("UPDATE deployments SET name = ?2 WHERE id = ?1", params![deployment_id, name])
    }

    fn set_deployment_pipeline(&self, deployment_id: &str, pipeline: &str) -> Result<(), String> {
        self.execute("UPDATE deployments SET pipeline = ?2 WHERE id = ?1", params![deployment_id, pipeline])
    }

    fn reopen_deployment(&self, deployment_id: &str) -> Result<(), String> {
        self.execute("UPDATE deployments SET closed_ms = NULL WHERE id = ?1", params![deployment_id])
    }

    fn close_deployment(&self, deployment_id: &str, closed_ms: i64) -> Result<(), String> {
        self.execute("UPDATE deployments SET closed_ms = ?2 WHERE id = ?1", params![deployment_id, closed_ms])
    }

    fn delete_deployment(&self, deployment_id: &str) -> Result<(), String> {
        let transaction = self.database.unchecked_transaction().map_err(database_error)?;
        [
            "DELETE FROM parts WHERE mission IN (SELECT id FROM missions WHERE deployment = ?1)",
            "DELETE FROM worktrees WHERE mission IN (SELECT id FROM missions WHERE deployment = ?1)",
            "DELETE FROM delivered_entries WHERE entry IN (SELECT id FROM entries WHERE deployment = ?1)",
            "DELETE FROM entries WHERE deployment = ?1",
            "DELETE FROM missions WHERE deployment = ?1",
            "DELETE FROM running_sessions WHERE deployment = ?1",
            "DELETE FROM envelopes WHERE deployment = ?1",
            "DELETE FROM decisions WHERE deployment = ?1",
            "DELETE FROM deployments WHERE id = ?1",
        ]
        .iter()
        .try_for_each(|sql| transaction.execute(sql, params![deployment_id]).map(|_| ()))
        .map_err(database_error)?;
        transaction.commit().map_err(database_error)
    }

    fn add_mission(&self, mission: &MissionId, deployment_id: &str, title: &str, file: &str) -> Result<(), String> {
        self.execute("INSERT INTO missions (id, deployment, title, file) VALUES (?1, ?2, ?3, ?4)", params![mission.as_str(), deployment_id, title, file])
    }

    fn mission_records(&self, deployment_id: &str) -> Result<Vec<MissionRecord>, String> {
        self.query_all("SELECT id, title, file FROM missions WHERE deployment = ?1 ORDER BY id", [deployment_id], mission_record_from_row)
    }

    fn add_entry(&self, deployment_id: &str, author: &str, entry: &NewEntry) -> Result<Entry, String> {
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

    fn entry(&self, deployment_id: &str, entry_id: i64) -> Result<Option<Entry>, String> {
        self.database
            .query_row(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE id = ?1 AND deployment = ?2"), params![entry_id, deployment_id], entry_from_row)
            .optional()
            .map_err(database_error)
    }

    fn all_entries(&self, deployment_id: &str) -> Result<Vec<Entry>, String> {
        self.query_all(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE deployment = ?1 ORDER BY id"), [deployment_id], entry_from_row)
    }

    fn recent_entries_of_kind(&self, kind: EntryKind, count: usize) -> Result<Vec<Entry>, String> {
        let newest_first = self.query_all(
            &format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE kind = ?1 ORDER BY id DESC LIMIT ?2"),
            params![kind.as_str(), count as i64],
            entry_from_row,
        )?;
        Ok(newest_first.into_iter().rev().collect())
    }

    fn undelivered_entries(&self, deployment_id: &str, position: &str, mission: Option<&MissionId>) -> Result<Vec<Entry>, String> {
        let addressed = self.query_all(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM entries
                 WHERE deployment = ?1 AND to_position = ?2 AND id NOT IN (SELECT entry FROM delivered_entries) ORDER BY id"
            ),
            [deployment_id, position],
            entry_from_row,
        )?;
        let kept = addressed
            .into_iter()
            .filter(|entry| entry.kind.is_delivered())
            .map(|entry| self.is_stale(&entry, position, mission).map(|is_stale| (!is_stale).then_some(entry)))
            .collect::<Result<Vec<Option<Entry>>, String>>()?;
        Ok(kept.into_iter().flatten().collect())
    }

    fn mark_delivered(&self, entry_ids: &[i64]) -> Result<(), String> {
        entry_ids
            .iter()
            .try_for_each(|entry_id| self.execute("INSERT OR IGNORE INTO delivered_entries (entry) VALUES (?1)", [entry_id]))
    }

    fn mark_undelivered(&self, entry_ids: &[i64]) -> Result<(), String> {
        entry_ids.iter().try_for_each(|entry_id| self.execute("DELETE FROM delivered_entries WHERE entry = ?1", [entry_id]))
    }

    fn worktree(&self, mission: &MissionId) -> Result<Option<Worktree>, String> {
        self.database
            .query_row(
                "SELECT path, branch, base, base_commit, is_removed FROM worktrees WHERE mission = ?1",
                [mission.as_str()],
                worktree_from_row,
            )
            .optional()
            .map_err(database_error)
    }

    fn add_worktree(&self, mission: &MissionId, worktree: &Worktree) -> Result<(), String> {
        self.execute(
            "INSERT INTO worktrees (mission, path, branch, base, base_commit) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![mission.as_str(), worktree.path, worktree.branch, worktree.base, worktree.base_commit],
        )
    }

    fn mark_worktree_removed(&self, mission: &MissionId) -> Result<(), String> {
        self.execute("UPDATE worktrees SET is_removed = 1 WHERE mission = ?1", [mission.as_str()])
    }

    fn add_part(&self, checkout: &PartCheckout) -> Result<(), String> {
        let part = &checkout.part;
        self.execute(
            "INSERT INTO parts (mission, number, brief, path, branch) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![part.mission.as_str(), part.number, part.brief, checkout.path, checkout.branch],
        )
    }

    fn parts(&self, mission: &MissionId) -> Result<Vec<PartCheckout>, String> {
        self.query_all(
            "SELECT mission, number, brief, path, branch, is_merged FROM parts WHERE mission = ?1 ORDER BY number",
            [mission.as_str()],
            part_from_row,
        )
    }

    fn mark_part_merged(&self, mission: &MissionId, number: u32) -> Result<(), String> {
        self.execute("UPDATE parts SET is_merged = 1 WHERE mission = ?1 AND number = ?2", params![mission.as_str(), number])
    }

    fn record_running_session(&self, session: &RunningSession) -> Result<(), String> {
        self.execute(
            "INSERT OR REPLACE INTO running_sessions (deployment, position, mission, part, session_id) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session.deployment, session.position, session.mission.as_ref().map(MissionId::as_str), session.part, session.session_id],
        )
    }

    fn forget_running_session(&self, session_id: &str) -> Result<(), String> {
        self.execute("DELETE FROM running_sessions WHERE session_id = ?1", [session_id])
    }

    fn forget_running_sessions(&self, deployment_id: &str) -> Result<(), String> {
        self.execute("DELETE FROM running_sessions WHERE deployment = ?1", [deployment_id])
    }

    fn running_sessions(&self, deployment_id: &str) -> Result<Vec<RunningSession>, String> {
        self.query_all(
            "SELECT deployment, position, mission, part, session_id FROM running_sessions WHERE deployment = ?1 ORDER BY position",
            [deployment_id],
            running_session_from_row,
        )
    }

    fn append_envelope(&self, deployment_id: Option<&str>, envelope: &Envelope) -> Result<(), String> {
        let EnvelopeColumns {
            id, at_ms, type_name, name, actor_kind, actor_machine, actor_deployment, actor_position, actor_via,
            subject_folder, subject_deployment, subject_mission, subject_part, subject_position, cause, reply_to, json,
        } = envelope_columns(envelope)?;
        self.execute(
            "INSERT INTO envelopes (id, recorded_at_ms, at_ms, type, name, actor_kind, actor_machine, actor_deployment, actor_position, actor_via,
                 deployment, subject_folder, subject_deployment, subject_mission, subject_part, subject_position, cause, reply_to, envelope)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT (id) DO NOTHING",
            params![
                id, now_ms(), at_ms, type_name, name, actor_kind, actor_machine, actor_deployment, actor_position, actor_via,
                deployment_id, subject_folder, subject_deployment, subject_mission, subject_part, subject_position, cause, reply_to, json.to_string()
            ],
        )
    }

    fn envelopes_after(&self, place: i64, limit: usize) -> Result<Vec<RecordedEnvelope>, String> {
        let limit = i64::try_from(limit).map_err(|_| format!("can't ask for {limit} envelopes"))?;
        self.query_all("SELECT sequence, envelope FROM envelopes WHERE sequence > ?1 ORDER BY sequence LIMIT ?2", params![place, limit], recorded_envelope_from_row)
    }

    fn envelope(&self, id: Ulid) -> Result<Option<RecordedEnvelope>, String> {
        self.database
            .query_row("SELECT sequence, envelope FROM envelopes WHERE id = ?1", [id.to_string()], recorded_envelope_from_row)
            .optional()
            .map_err(database_error)
    }

    fn record_days(&self) -> Result<Vec<RecordDay>, String> {
        self.query_all(
            "SELECT recorded_at_ms / ?1 AS day, max(sequence), sum(length(CAST(envelope AS BLOB))) FROM envelopes GROUP BY day ORDER BY day",
            [MILLISECONDS_PER_DAY],
            record_day_from_row,
        )
    }

    fn forget_envelopes_through(&self, place: i64) -> Result<(), String> {
        self.execute("DELETE FROM envelopes WHERE sequence <= ?1", [place])
    }

    fn add_decision(&self, record: &DecisionRecord) -> Result<(), String> {
        let DecisionColumns {
            id, at_ms, deployment, mission, kind, decided_by_position, decided_by_operator, decided_by_harness, decided_by_model,
            options, choice, situation, text, decision,
        } = decision_columns(record)?;
        self.execute(
            "INSERT INTO decisions (id, at_ms, deployment, mission, kind, decided_by_position, decided_by_operator, decided_by_harness, decided_by_model,
                 options, choice, situation, text, decision)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT (id) DO NOTHING",
            params![
                id, at_ms, deployment, mission, kind, decided_by_position, decided_by_operator, decided_by_harness, decided_by_model,
                options.to_string(), choice, situation.to_string(), text, decision.to_string()
            ],
        )
    }

    fn judge_decision(&self, decision_id: Ulid, judgment: &Judgment, judged_at_ms: i64) -> Result<(), String> {
        let changed = self
            .database
            .execute(
                "UPDATE decisions SET outcome = ?2, reason = ?3, evidence = ?4, judged_at_ms = ?5 WHERE id = ?1",
                params![decision_id.to_string(), judgment.outcome.as_str(), judgment.reason.as_str(), judgment.evidence.to_string(), judged_at_ms],
            )
            .map_err(database_error)?;
        match changed {
            0 => Err(format!("no decision {decision_id} to judge")),
            _ => Ok(()),
        }
    }

    fn decisions(&self, deployment_id: &str, mission: Option<&MissionId>) -> Result<Vec<DecisionRecord>, String> {
        self.query_all(
            &format!("SELECT {DECISION_COLUMNS} FROM decisions WHERE deployment = ?1 AND (?2 IS NULL OR mission = ?2) ORDER BY at_ms, id"),
            params![deployment_id, mission.map(MissionId::as_str)],
            decision_from_row,
        )
    }

    fn reader_places(&self) -> Result<Vec<ReaderPlace>, String> {
        self.query_all("SELECT reader, sequence, has_fallen_behind FROM reader_places ORDER BY reader", [], reader_place_from_row)
    }

    fn save_reader_place(&self, place: &ReaderPlace) -> Result<(), String> {
        self.execute(
            "INSERT OR REPLACE INTO reader_places (reader, sequence, has_fallen_behind) VALUES (?1, ?2, ?3)",
            params![place.reader, place.sequence, place.has_fallen_behind],
        )
    }
}

#[cfg(test)]
mod tests {
    use legion_proto::LogFilter;

    use super::*;

    #[test]
    fn entries_never_change_or_go_while_their_deployment_is_open() {
        let store = SqliteStore::open(Path::new(":memory:")).unwrap();
        let deployment = Deployment { id: "r".into(), name: "feature".into(), folder: String::new(), pipeline: "feature".into(), started_ms: 1, closed_ms: None };
        store.add_deployment(&deployment).unwrap();
        let note = NewEntry { kind: EntryKind::Note, mission: None, to: None, text: "one".into(), answers: None };
        store.add_entry("r", "builder", &note).unwrap();
        assert!(store.execute("UPDATE entries SET text = 'x'", []).is_err());
        assert!(store.execute("DELETE FROM entries", []).is_err());
        assert_eq!(store.entries("r", &LogFilter::default()).unwrap().len(), 1);
    }
}
