//! A store in a Postgres database: the deployments it keeps, their missions
//! and their logs. Many stores share one database, each known by its name.

use std::sync::{Arc, LazyLock};

use legion_proto::{Deployment, Entry, EntryKind, Envelope, Judgment, MissionId, NewEntry, Part};
use legion_store::{
    decision_columns, decision_record, envelope_columns, now_ms, recorded_envelope, DecisionColumns, DecisionRecord, EnvelopeColumns, MissionRecord, PartCheckout, ReaderPlace, RecordDay, RecordedEnvelope, RunningSession, Store, StoredDecision, Worktree,
    LEGIOND_STOPPED_REASON, MILLISECONDS_PER_DAY, RESTARTED_FRESH_REASON,
};
use tokio_postgres::{types::FromSql, Row};
use ulid::Ulid;

use crate::postgres_database::{database_error, PostgresDatabase};

const ENTRY_COLUMNS: &str = "id, deployment, at_ms, mission, from_position, to_position, kind, text, answers";

/// SQL true for a session-ended entry, aliased `row`, that ended the
/// position's work for good, in `UNDELIVERED_ENTRIES`. Ends from before they
/// named their position say it at the start of their text.
fn ends_the_position_for_good(row: &str) -> String {
    format!(
        "{row}.deployment = $1 AND {row}.kind = $7
         AND ({row}.to_position = $2 OR ({row}.to_position IS NULL AND (starts_with({row}.text, $2 || '''s session') OR starts_with({row}.text, $2 || ' was idle'))))
         AND strpos({row}.text, $8) = 0 AND strpos({row}.text, $9) = 0"
    )
}

/// Entries addressed to $2 in deployment $1 that no session has had, less
/// a pause note a resume replaced and, for a session on a mission ($3), what
/// an earlier session of the position left behind: posted while one ran,
/// with an end for good and a newer start since. A handover restart and a
/// legiond restart end a session without ending the position's work. One
/// query, since each trip to the database crosses the network.
/// $4 to $7: the paused, resumed, session-started and session-ended kinds;
/// $8 and $9: the reasons that don't end the work.
static UNDELIVERED_ENTRIES: LazyLock<String> = LazyLock::new(|| {
    let ending = ends_the_position_for_good("ended");
    format!(
        "SELECT {ENTRY_COLUMNS} FROM entries addressed
         WHERE addressed.deployment = $1 AND addressed.to_position = $2
           AND NOT EXISTS (SELECT 1 FROM delivered_entries WHERE entry = addressed.id)
           AND NOT (addressed.kind = $4 AND EXISTS (
               SELECT 1 FROM entries resumed WHERE resumed.deployment = $1 AND resumed.id > addressed.id
                 AND resumed.mission IS NOT DISTINCT FROM addressed.mission AND resumed.kind = $5))
           AND NOT ($3 AND EXISTS (
               SELECT 1 FROM entries started WHERE started.deployment = $1 AND started.kind = $6 AND started.from_position = $2 AND started.id < addressed.id
                 AND NOT EXISTS (SELECT 1 FROM entries ended WHERE {ending} AND ended.id > started.id AND ended.id < addressed.id))
             AND EXISTS (
               SELECT 1 FROM entries ended WHERE {ending} AND ended.id > addressed.id
                 AND EXISTS (SELECT 1 FROM entries newer WHERE newer.deployment = $1 AND newer.kind = $6 AND newer.from_position = $2 AND newer.id > ended.id)))
         ORDER BY addressed.id"
    )
});

pub struct PostgresStore {
    database: Arc<PostgresDatabase>,
    /// Which deployments in the database are this store's.
    name: String,
}

fn column<'row, T: FromSql<'row>>(row: &'row Row, name: &str) -> Result<T, String> {
    row.try_get(name).map_err(database_error)
}

fn part_number(stored: i64) -> Result<u32, String> {
    u32::try_from(stored).map_err(|_| format!("database: part number {stored} is out of range"))
}

fn entry_from_row(row: &Row) -> Result<Entry, String> {
    let kind_name: String = column(row, "kind")?;
    let kind = EntryKind::parse(&kind_name).ok_or_else(|| format!("database: unknown entry kind {kind_name}"))?;
    Ok(Entry {
        id: column(row, "id")?,
        deployment: column(row, "deployment")?,
        at_ms: column(row, "at_ms")?,
        mission: column::<Option<String>>(row, "mission")?.map(MissionId::new),
        from: column(row, "from_position")?,
        to: column(row, "to_position")?,
        kind,
        text: column(row, "text")?,
        answers: column(row, "answers")?,
    })
}

fn recorded_envelope_from_row(row: &Row) -> Result<RecordedEnvelope, String> {
    recorded_envelope(column(row, "sequence")?, column(row, "envelope")?)
}

const DECISION_COLUMNS: &str = "id, at_ms, deployment, mission, decision, reason, evidence, judged_at_ms";

fn decision_from_row(row: &Row) -> Result<DecisionRecord, String> {
    decision_record(StoredDecision {
        id: column(row, "id")?,
        at_ms: column(row, "at_ms")?,
        deployment: column(row, "deployment")?,
        mission: column(row, "mission")?,
        decision: column(row, "decision")?,
        reason: column(row, "reason")?,
        evidence: column(row, "evidence")?,
        judged_at_ms: column(row, "judged_at_ms")?,
    })
}

fn record_day_from_row(row: &Row) -> Result<RecordDay, String> {
    Ok(RecordDay { day: column(row, "day")?, last_sequence: column(row, "last_sequence")?, byte_count: column(row, "byte_count")? })
}

fn reader_place_from_row(row: &Row) -> Result<ReaderPlace, String> {
    Ok(ReaderPlace { reader: column(row, "reader")?, sequence: column(row, "sequence")?, has_fallen_behind: column(row, "has_fallen_behind")? })
}

fn deployment_from_row(row: &Row) -> Result<Deployment, String> {
    Ok(Deployment {
        id: column(row, "id")?,
        name: column(row, "name")?,
        folder: String::new(),
        pipeline: column(row, "pipeline")?,
        started_ms: column(row, "started_ms")?,
        closed_ms: column(row, "closed_ms")?,
    })
}

fn mission_record_from_row(row: &Row) -> Result<MissionRecord, String> {
    Ok(MissionRecord { id: MissionId::new(column::<String>(row, "id")?), title: column(row, "title")?, file: column(row, "file")? })
}

fn part_from_row(row: &Row) -> Result<PartCheckout, String> {
    let part = Part {
        mission: MissionId::new(column::<String>(row, "mission")?),
        number: part_number(column(row, "number")?)?,
        brief: column(row, "brief")?,
        is_merged: column(row, "is_merged")?,
    };
    Ok(PartCheckout { part, path: column(row, "path")?, branch: column(row, "branch")? })
}

fn running_session_from_row(row: &Row) -> Result<RunningSession, String> {
    Ok(RunningSession {
        deployment: column(row, "deployment")?,
        position: column(row, "position")?,
        mission: column::<Option<String>>(row, "mission")?.map(MissionId::new),
        part: column::<Option<i64>>(row, "part")?.map(part_number).transpose()?,
        session_id: column(row, "session_id")?,
    })
}

fn worktree_from_row(row: &Row) -> Result<Worktree, String> {
    Ok(Worktree {
        path: column(row, "path")?,
        branch: column(row, "branch")?,
        base: column(row, "base")?,
        base_commit: column(row, "base_commit")?,
        is_removed: column(row, "is_removed")?,
    })
}

/// Tagged with a mission other than the one the session is on.
fn is_another_missions(entry: &Entry, mission: Option<&MissionId>) -> bool {
    mission.is_some_and(|own| entry.mission.as_ref().is_some_and(|other| other != own))
}

impl PostgresStore {
    /// The store named `name` in the database; it has nothing until a deployment is added.
    pub fn open(database: Arc<PostgresDatabase>, name: &str) -> PostgresStore {
        PostgresStore { database, name: name.to_string() }
    }

    fn read_all<T>(rows: Vec<Row>, read_row: fn(&Row) -> Result<T, String>) -> Result<Vec<T>, String> {
        rows.iter().map(read_row).collect()
    }
}

impl Store for PostgresStore {
    fn deployments(&self) -> Result<Vec<Deployment>, String> {
        let rows = self.database.query("SELECT id, name, pipeline, started_ms, closed_ms FROM deployments WHERE store = $1 ORDER BY started_ms", &[&self.name])?;
        Self::read_all(rows, deployment_from_row)
    }

    fn add_deployment(&self, deployment: &Deployment) -> Result<(), String> {
        self.database.execute(
            "INSERT INTO deployments (id, store, name, pipeline, started_ms) VALUES ($1, $2, $3, $4, $5)",
            &[&deployment.id, &self.name, &deployment.name, &deployment.pipeline, &deployment.started_ms],
        )
    }

    fn rename_deployment(&self, deployment_id: &str, name: &str) -> Result<(), String> {
        self.database.execute("UPDATE deployments SET name = $2 WHERE id = $1", &[&deployment_id, &name])
    }

    fn set_deployment_pipeline(&self, deployment_id: &str, pipeline: &str) -> Result<(), String> {
        self.database.execute("UPDATE deployments SET pipeline = $2 WHERE id = $1", &[&deployment_id, &pipeline])
    }

    fn reopen_deployment(&self, deployment_id: &str) -> Result<(), String> {
        self.database.execute("UPDATE deployments SET closed_ms = NULL WHERE id = $1", &[&deployment_id])
    }

    fn close_deployment(&self, deployment_id: &str, closed_ms: i64) -> Result<(), String> {
        self.database.execute("UPDATE deployments SET closed_ms = $2 WHERE id = $1", &[&deployment_id, &closed_ms])
    }

    fn delete_deployment(&self, deployment_id: &str) -> Result<(), String> {
        self.database.execute_together(
            &[
                "DELETE FROM parts WHERE mission IN (SELECT id FROM missions WHERE deployment = $1)",
                "DELETE FROM worktrees WHERE mission IN (SELECT id FROM missions WHERE deployment = $1)",
                "DELETE FROM delivered_entries WHERE entry IN (SELECT id FROM entries WHERE deployment = $1)",
                "DELETE FROM entries WHERE deployment = $1",
                "DELETE FROM missions WHERE deployment = $1",
                "DELETE FROM running_sessions WHERE deployment = $1",
                "DELETE FROM envelopes WHERE deployment = $1",
                "DELETE FROM decisions WHERE deployment = $1",
                "DELETE FROM deployments WHERE id = $1",
            ],
            &[&deployment_id],
        )
    }

    fn add_mission(&self, mission: &MissionId, deployment_id: &str, title: &str, file: &str) -> Result<(), String> {
        self.database.execute("INSERT INTO missions (id, deployment, title, file) VALUES ($1, $2, $3, $4)", &[&mission.as_str(), &deployment_id, &title, &file])
    }

    fn mission_records(&self, deployment_id: &str) -> Result<Vec<MissionRecord>, String> {
        let rows = self.database.query("SELECT id, title, file FROM missions WHERE deployment = $1 ORDER BY id", &[&deployment_id])?;
        Self::read_all(rows, mission_record_from_row)
    }

    fn add_entry(&self, deployment_id: &str, author: &str, entry: &NewEntry) -> Result<Entry, String> {
        let added = self.database.query(
            &format!(
                "INSERT INTO entries (deployment, at_ms, mission, from_position, to_position, kind, text, answers)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {ENTRY_COLUMNS}"
            ),
            &[&deployment_id, &now_ms(), &entry.mission, &author, &entry.to, &entry.kind.as_str(), &entry.text, &entry.answers],
        )?;
        let added_row = added.first().ok_or("database: adding an entry returned nothing")?;
        entry_from_row(added_row)
    }

    fn entry(&self, deployment_id: &str, entry_id: i64) -> Result<Option<Entry>, String> {
        let found = self.database.query_optional(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE id = $1 AND deployment = $2"), &[&entry_id, &deployment_id])?;
        found.as_ref().map(entry_from_row).transpose()
    }

    fn all_entries(&self, deployment_id: &str) -> Result<Vec<Entry>, String> {
        let rows = self.database.query(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE deployment = $1 ORDER BY id"), &[&deployment_id])?;
        Self::read_all(rows, entry_from_row)
    }

    fn recent_entries_of_kind(&self, kind: EntryKind, count: usize) -> Result<Vec<Entry>, String> {
        let limit = i64::try_from(count).map_err(|_| format!("can't ask for {count} entries"))?;
        let rows = self.database.query(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM entries
                 WHERE kind = $1 AND deployment IN (SELECT id FROM deployments WHERE store = $2) ORDER BY id DESC LIMIT $3"
            ),
            &[&kind.as_str(), &self.name, &limit],
        )?;
        let newest_first = Self::read_all(rows, entry_from_row)?;
        Ok(newest_first.into_iter().rev().collect())
    }

    fn undelivered_entries(&self, deployment_id: &str, position: &str, mission: Option<&MissionId>) -> Result<Vec<Entry>, String> {
        let is_on_a_mission = mission.is_some();
        let rows = self.database.query(
            &UNDELIVERED_ENTRIES,
            &[
                &deployment_id,
                &position,
                &is_on_a_mission,
                &EntryKind::Paused.as_str(),
                &EntryKind::Resumed.as_str(),
                &EntryKind::SessionStarted.as_str(),
                &EntryKind::SessionEnded.as_str(),
                &format!("({RESTARTED_FRESH_REASON})"),
                &format!("({LEGIOND_STOPPED_REASON})"),
            ],
        )?;
        let addressed = Self::read_all(rows, entry_from_row)?;
        Ok(addressed.into_iter().filter(|entry| entry.kind.is_delivered() && !is_another_missions(entry, mission)).collect())
    }

    fn mark_delivered(&self, entry_ids: &[i64]) -> Result<(), String> {
        self.database.execute("INSERT INTO delivered_entries (entry) SELECT unnest($1::BIGINT[]) ON CONFLICT DO NOTHING", &[&entry_ids])
    }

    fn mark_undelivered(&self, entry_ids: &[i64]) -> Result<(), String> {
        self.database.execute("DELETE FROM delivered_entries WHERE entry = ANY($1)", &[&entry_ids])
    }

    fn worktree(&self, mission: &MissionId) -> Result<Option<Worktree>, String> {
        let found = self.database.query_optional("SELECT path, branch, base, base_commit, is_removed FROM worktrees WHERE mission = $1", &[&mission.as_str()])?;
        found.as_ref().map(worktree_from_row).transpose()
    }

    fn add_worktree(&self, mission: &MissionId, worktree: &Worktree) -> Result<(), String> {
        self.database.execute(
            "INSERT INTO worktrees (mission, path, branch, base, base_commit) VALUES ($1, $2, $3, $4, $5)",
            &[&mission.as_str(), &worktree.path, &worktree.branch, &worktree.base, &worktree.base_commit],
        )
    }

    fn mark_worktree_removed(&self, mission: &MissionId) -> Result<(), String> {
        self.database.execute("UPDATE worktrees SET is_removed = TRUE WHERE mission = $1", &[&mission.as_str()])
    }

    fn add_part(&self, checkout: &PartCheckout) -> Result<(), String> {
        let part = &checkout.part;
        self.database.execute(
            "INSERT INTO parts (mission, number, brief, path, branch) VALUES ($1, $2, $3, $4, $5)",
            &[&part.mission.as_str(), &i64::from(part.number), &part.brief, &checkout.path, &checkout.branch],
        )
    }

    fn parts(&self, mission: &MissionId) -> Result<Vec<PartCheckout>, String> {
        let rows = self.database.query("SELECT mission, number, brief, path, branch, is_merged FROM parts WHERE mission = $1 ORDER BY number", &[&mission.as_str()])?;
        Self::read_all(rows, part_from_row)
    }

    fn mark_part_merged(&self, mission: &MissionId, number: u32) -> Result<(), String> {
        self.database.execute("UPDATE parts SET is_merged = TRUE WHERE mission = $1 AND number = $2", &[&mission.as_str(), &i64::from(number)])
    }

    fn record_running_session(&self, session: &RunningSession) -> Result<(), String> {
        self.database.execute(
            "INSERT INTO running_sessions (deployment, position, mission, part, session_id) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (deployment, position) DO UPDATE SET mission = EXCLUDED.mission, part = EXCLUDED.part, session_id = EXCLUDED.session_id",
            &[&session.deployment, &session.position, &session.mission.as_ref().map(MissionId::as_str), &session.part.map(i64::from), &session.session_id],
        )
    }

    fn forget_running_session(&self, session_id: &str) -> Result<(), String> {
        self.database.execute(
            "DELETE FROM running_sessions WHERE session_id = $1 AND deployment IN (SELECT id FROM deployments WHERE store = $2)",
            &[&session_id, &self.name],
        )
    }

    fn forget_running_sessions(&self, deployment_id: &str) -> Result<(), String> {
        self.database.execute("DELETE FROM running_sessions WHERE deployment = $1", &[&deployment_id])
    }

    fn running_sessions(&self, deployment_id: &str) -> Result<Vec<RunningSession>, String> {
        let rows = self.database.query(
            "SELECT deployment, position, mission, part, session_id FROM running_sessions WHERE deployment = $1 ORDER BY position",
            &[&deployment_id],
        )?;
        Self::read_all(rows, running_session_from_row)
    }

    fn append_envelope(&self, deployment_id: Option<&str>, envelope: &Envelope) -> Result<(), String> {
        let EnvelopeColumns {
            id, at_ms, type_name, name, actor_kind, actor_machine, actor_deployment, actor_position, actor_via,
            subject_folder, subject_deployment, subject_mission, subject_part, subject_position, cause, reply_to, json,
        } = envelope_columns(envelope)?;
        self.database.execute(
            "INSERT INTO envelopes (store, id, recorded_at_ms, at_ms, type, name, actor_kind, actor_machine, actor_deployment, actor_position, actor_via,
                 deployment, subject_folder, subject_deployment, subject_mission, subject_part, subject_position, cause, reply_to, envelope)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)
             ON CONFLICT (store, id) DO NOTHING",
            &[
                &self.name, &id, &now_ms(), &at_ms, &type_name, &name, &actor_kind, &actor_machine, &actor_deployment, &actor_position, &actor_via,
                &deployment_id, &subject_folder, &subject_deployment, &subject_mission, &subject_part, &subject_position, &cause, &reply_to, &json,
            ],
        )
    }

    fn envelopes_after(&self, place: i64, limit: usize) -> Result<Vec<RecordedEnvelope>, String> {
        let limit = i64::try_from(limit).map_err(|_| format!("can't ask for {limit} envelopes"))?;
        let rows = self.database.query(
            "SELECT sequence, envelope FROM envelopes WHERE store = $1 AND sequence > $2 ORDER BY sequence LIMIT $3",
            &[&self.name, &place, &limit],
        )?;
        Self::read_all(rows, recorded_envelope_from_row)
    }

    fn envelope(&self, id: Ulid) -> Result<Option<RecordedEnvelope>, String> {
        let found = self.database.query_optional("SELECT sequence, envelope FROM envelopes WHERE store = $1 AND id = $2", &[&self.name, &id.to_string()])?;
        found.as_ref().map(recorded_envelope_from_row).transpose()
    }

    fn record_days(&self) -> Result<Vec<RecordDay>, String> {
        let rows = self.database.query(
            "SELECT recorded_at_ms / $2 AS day, max(sequence) AS last_sequence, sum(octet_length(envelope::TEXT))::BIGINT AS byte_count
             FROM envelopes WHERE store = $1 GROUP BY day ORDER BY day",
            &[&self.name, &MILLISECONDS_PER_DAY],
        )?;
        Self::read_all(rows, record_day_from_row)
    }

    fn forget_envelopes_through(&self, place: i64) -> Result<(), String> {
        self.database.execute("DELETE FROM envelopes WHERE store = $1 AND sequence <= $2", &[&self.name, &place])
    }

    fn add_decision(&self, record: &DecisionRecord) -> Result<(), String> {
        let DecisionColumns {
            id, at_ms, deployment, mission, kind, decided_by_position, decided_by_operator, decided_by_harness, decided_by_model,
            options, choice, situation, text, decision,
        } = decision_columns(record)?;
        self.database.execute(
            "INSERT INTO decisions (store, id, at_ms, deployment, mission, kind, decided_by_position, decided_by_operator, decided_by_harness, decided_by_model,
                 options, choice, situation, text, decision)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
             ON CONFLICT (store, id) DO NOTHING",
            &[
                &self.name, &id, &at_ms, &deployment, &mission, &kind, &decided_by_position, &decided_by_operator, &decided_by_harness, &decided_by_model,
                &options, &choice, &situation, &text, &decision,
            ],
        )
    }

    fn judge_decision(&self, decision_id: Ulid, judgment: &Judgment, judged_at_ms: i64) -> Result<(), String> {
        let changed = self.database.execute_counting(
            "UPDATE decisions SET outcome = $3, reason = $4, evidence = $5, judged_at_ms = $6 WHERE store = $1 AND id = $2",
            &[&self.name, &decision_id.to_string(), &judgment.outcome.as_str(), &judgment.reason.as_str(), &judgment.evidence.to_string(), &judged_at_ms],
        )?;
        match changed {
            0 => Err(format!("no decision {decision_id} to judge")),
            _ => Ok(()),
        }
    }

    fn decisions(&self, deployment_id: &str, mission: Option<&MissionId>) -> Result<Vec<DecisionRecord>, String> {
        let rows = self.database.query(
            &format!("SELECT {DECISION_COLUMNS} FROM decisions WHERE store = $1 AND deployment = $2 AND ($3::TEXT IS NULL OR mission = $3) ORDER BY at_ms, id"),
            &[&self.name, &deployment_id, &mission.map(MissionId::as_str)],
        )?;
        Self::read_all(rows, decision_from_row)
    }

    fn reader_places(&self) -> Result<Vec<ReaderPlace>, String> {
        let rows = self.database.query("SELECT reader, sequence, has_fallen_behind FROM reader_places WHERE store = $1 ORDER BY reader", &[&self.name])?;
        Self::read_all(rows, reader_place_from_row)
    }

    fn save_reader_place(&self, place: &ReaderPlace) -> Result<(), String> {
        self.database.execute(
            "INSERT INTO reader_places (store, reader, sequence, has_fallen_behind) VALUES ($1, $2, $3, $4)
             ON CONFLICT (store, reader) DO UPDATE SET sequence = EXCLUDED.sequence, has_fallen_behind = EXCLUDED.has_fallen_behind",
            &[&self.name, &place.reader, &place.sequence, &place.has_fallen_behind],
        )
    }
}

#[cfg(test)]
mod tests {
    use legion_proto::LogFilter;
    use legion_store::testing::test_mission_id;

    use super::*;
    use crate::testing::{fresh_test_store, test_connection_file, throwaway_database, unique_test_schema_name};

    fn deployment(id: &str, started_ms: i64) -> Deployment {
        Deployment { id: id.into(), name: id.into(), folder: String::new(), pipeline: "feature".into(), started_ms, closed_ms: None }
    }

    fn note(kind: EntryKind, text: &str) -> NewEntry {
        NewEntry { kind, mission: None, to: None, text: text.into(), answers: None }
    }

    fn running(deployment: &str, session_id: &str) -> RunningSession {
        RunningSession { deployment: deployment.into(), position: "builder".into(), mission: Some(test_mission_id(1)), part: Some(2), session_id: session_id.into() }
    }

    #[test]
    fn entries_never_change_or_go_while_their_deployment_is_open() {
        let Some(store) = fresh_test_store() else { return };
        store.add_deployment(&deployment("r", 1)).unwrap();
        store.add_entry("r", "builder", &note(EntryKind::Note, "one")).unwrap();
        let changing = store.database.execute("UPDATE entries SET text = 'x'", &[]).unwrap_err();
        assert!(changing.contains("deployment log entries never change"), "{changing}");
        let removing = store.database.execute("DELETE FROM entries", &[]).unwrap_err();
        assert!(removing.contains("only removed with their closed deployment"), "{removing}");
        assert!(store.database.execute("TRUNCATE entries", &[]).is_err());
        assert_eq!(store.entries("r", &LogFilter::default()).unwrap().len(), 1);
    }

    #[test]
    fn stores_sharing_a_database_keep_to_their_own_deployments() {
        let Some(connection_file) = test_connection_file() else { return };
        let database = throwaway_database(&connection_file, &unique_test_schema_name());
        let first = PostgresStore::open(database.clone(), "folder-a/first");
        let second = PostgresStore::open(database.clone(), "folder-b/second");
        first.add_deployment(&deployment("first", 1)).unwrap();
        second.add_deployment(&deployment("second", 2)).unwrap();
        first.add_entry("first", "commander", &note(EntryKind::Postmortem, "first's")).unwrap();
        second.add_entry("second", "commander", &note(EntryKind::Postmortem, "second's")).unwrap();
        first.record_running_session(&running("first", "same")).unwrap();
        second.record_running_session(&running("second", "same")).unwrap();

        assert_eq!(first.deployments().unwrap().into_iter().map(|deployment| deployment.id).collect::<Vec<_>>(), ["first"]);
        let first_postmortems = first.recent_entries_of_kind(EntryKind::Postmortem, 5).unwrap();
        assert_eq!(first_postmortems.into_iter().map(|entry| entry.text).collect::<Vec<_>>(), ["first's"]);
        first.forget_running_session("same").unwrap();
        assert_eq!(second.running_sessions("second").unwrap(), [running("second", "same")], "only the first store's session went");
        let first_add = Envelope::new(legion_proto::Actor::legion("m"), legion_proto::Subject::in_deployment("first"), legion_proto::Body::Event(legion_proto::EventBody::SetupChanged {}));
        first.append_envelope(Some("first"), &first_add).unwrap();
        first.save_reader_place(&ReaderPlace { reader: "tcp".into(), sequence: 1, has_fallen_behind: false }).unwrap();
        assert!(second.envelopes_after(legion_store::RECORD_START, 10).unwrap().is_empty(), "a store reads only its own record");
        assert!(second.envelope(first_add.id).unwrap().is_none());
        assert!(second.record_days().unwrap().is_empty() && second.reader_places().unwrap().is_empty());
        second.forget_envelopes_through(i64::MAX).unwrap();
        assert_eq!(first.envelopes_after(legion_store::RECORD_START, 10).unwrap().len(), 1, "nor forgets another's");
        assert_eq!(database.store_names_starting_with("folder-a/").unwrap(), ["folder-a/first"]);
        assert_eq!(database.store_names_starting_with("").unwrap().len(), 2);
    }

    #[test]
    fn opening_the_schema_again_keeps_what_was_stored() {
        let Some(connection_file) = test_connection_file() else { return };
        let schema = unique_test_schema_name();
        let database = throwaway_database(&connection_file, &schema);
        PostgresStore::open(database.clone(), "kept").add_deployment(&deployment("r", 1)).unwrap();
        let connection_url = std::fs::read_to_string(&connection_file).unwrap();
        let reopened = PostgresDatabase::connect(connection_url.trim(), &schema).unwrap();
        let deployments = PostgresStore::open(Arc::new(reopened), "kept").deployments().unwrap();
        assert_eq!(deployments.into_iter().map(|deployment| deployment.id).collect::<Vec<_>>(), ["r"]);
    }

    #[test]
    fn the_record_is_read_on_after_a_reopen_of_the_schema() {
        let Some(connection_file) = test_connection_file() else { return };
        let schema = unique_test_schema_name();
        let database = throwaway_database(&connection_file, &schema);
        let connection_url = std::fs::read_to_string(&connection_file).unwrap();
        let reopen = || {
            let reopened = PostgresDatabase::connect(connection_url.trim(), &schema).unwrap();
            Box::new(PostgresStore::open(Arc::new(reopened), "kept")) as Box<dyn Store>
        };
        legion_store::testing::the_record_is_read_on_after_a_reopen(&PostgresStore::open(database, "kept"), reopen);
    }

    // legiond calls its store from tokio's own threads too.
    #[tokio::test(flavor = "current_thread")]
    async fn a_store_works_and_closes_on_a_single_threaded_runtime() {
        let Some(store) = fresh_test_store() else { return };
        store.add_deployment(&deployment("r", 1)).unwrap();
        assert_eq!(store.deployments().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_works_and_closes_on_a_runtime_worker_thread() {
        let Some(store) = fresh_test_store() else { return };
        store.add_deployment(&deployment("r", 1)).unwrap();
        assert_eq!(store.deployments().unwrap().len(), 1);
    }
}
