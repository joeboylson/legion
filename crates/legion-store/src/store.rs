//! The Store trait: what legiond keeps about deployments, their missions and
//! their logs, and the action record. Log entries are only ever added, and
//! an entry's ID counts up within its store. Every adapter must pass the
//! behavior suite in `testing`.

use legion_proto::{Deployment, Entry, EntryKind, Envelope, Judgment, LogFilter, Mission, MissionId, NewEntry};
use ulid::Ulid;

use crate::{
    entry_filter::entries_matching,
    mission_standing::mission_standing,
    records::{DecisionRecord, MissionRecord, PartCheckout, ReaderPlace, RecordDay, RecordedEnvelope, RunningSession, Worktree},
};

pub trait Store {
    /// Oldest first. Each comes back with no folder; the folder knows its own.
    fn deployments(&self) -> Result<Vec<Deployment>, String>;
    fn add_deployment(&self, deployment: &Deployment) -> Result<(), String>;
    fn rename_deployment(&self, deployment_id: &str, name: &str) -> Result<(), String>;
    fn set_deployment_pipeline(&self, deployment_id: &str, pipeline: &str) -> Result<(), String>;
    fn reopen_deployment(&self, deployment_id: &str) -> Result<(), String>;
    fn close_deployment(&self, deployment_id: &str, closed_ms: i64) -> Result<(), String>;
    /// Removes a closed deployment and everything recorded about it, at once,
    /// its share of the action record too. An open deployment's log stays,
    /// so this refuses one.
    fn delete_deployment(&self, deployment_id: &str) -> Result<(), String>;

    fn add_mission(&self, mission: &MissionId, deployment_id: &str, title: &str, file: &str) -> Result<(), String>;
    /// A deployment's missions, oldest first, without where each stands.
    fn mission_records(&self, deployment_id: &str) -> Result<Vec<MissionRecord>, String>;

    /// Stamped with the time it's added and given the next ID.
    fn add_entry(&self, deployment_id: &str, author: &str, entry: &NewEntry) -> Result<Entry, String>;
    fn entry(&self, deployment_id: &str, entry_id: i64) -> Result<Option<Entry>, String>;
    /// A deployment's whole log, oldest first.
    fn all_entries(&self, deployment_id: &str) -> Result<Vec<Entry>, String>;
    /// The newest entries of a kind across every deployment in the store,
    /// oldest first: what earlier runs left for later ones.
    fn recent_entries_of_kind(&self, kind: EntryKind, count: usize) -> Result<Vec<Entry>, String>;
    /// Entries addressed to a position that no session has been handed yet,
    /// for the session on `mission` (none for a session on no mission). Left
    /// out: another mission's entries, a pause note a resume replaced, and,
    /// for a session on a mission, what an earlier session of the position
    /// left behind. Entries posted while the position had no session wait
    /// for the next one.
    fn undelivered_entries(&self, deployment_id: &str, position: &str, mission: Option<&MissionId>) -> Result<Vec<Entry>, String>;
    fn mark_delivered(&self, entry_ids: &[i64]) -> Result<(), String>;
    /// Puts entries back among those not yet delivered, so the next session at their position gets them.
    fn mark_undelivered(&self, entry_ids: &[i64]) -> Result<(), String>;

    fn worktree(&self, mission: &MissionId) -> Result<Option<Worktree>, String>;
    fn add_worktree(&self, mission: &MissionId, worktree: &Worktree) -> Result<(), String>;
    fn mark_worktree_removed(&self, mission: &MissionId) -> Result<(), String>;

    fn add_part(&self, checkout: &PartCheckout) -> Result<(), String>;
    /// A mission's parts, by number.
    fn parts(&self, mission: &MissionId) -> Result<Vec<PartCheckout>, String>;
    fn mark_part_merged(&self, mission: &MissionId, number: u32) -> Result<(), String>;

    /// A new session in a position replaces whatever was recorded there.
    fn record_running_session(&self, session: &RunningSession) -> Result<(), String>;
    fn forget_running_session(&self, session_id: &str) -> Result<(), String>;
    fn forget_running_sessions(&self, deployment_id: &str) -> Result<(), String>;
    /// By position.
    fn running_sessions(&self, deployment_id: &str) -> Result<Vec<RunningSession>, String>;

    /// Adds an envelope to the end of the action record, stamped with when
    /// it's written, unless the record already has one with its ID: a
    /// repeat is dropped. `deployment_id` is the deployment whose record it
    /// belongs to; none for what's about no deployment.
    fn append_envelope(&self, deployment_id: Option<&str>, envelope: &Envelope) -> Result<(), String>;
    /// Up to `limit` envelopes written after `place`, in the order they were written.
    fn envelopes_after(&self, place: i64, limit: usize) -> Result<Vec<RecordedEnvelope>, String>;
    fn envelope(&self, id: Ulid) -> Result<Option<RecordedEnvelope>, String>;
    /// Each day the record has envelopes from, oldest first.
    fn record_days(&self) -> Result<Vec<RecordDay>, String>;
    /// Forgets the record's envelopes up to and including `place`. Places
    /// still count on from where they were.
    fn forget_envelopes_through(&self, place: i64) -> Result<(), String>;
    /// Every reader's place, by reader.
    fn reader_places(&self) -> Result<Vec<ReaderPlace>, String>;
    /// Replaces the reader's place, or adds it.
    fn save_reader_place(&self, place: &ReaderPlace) -> Result<(), String>;

    /// Keeps a decision, not yet judged. A repeat of its ID is dropped.
    fn add_decision(&self, decision: &DecisionRecord) -> Result<(), String>;
    /// Replaces how a decision turned out. A decision the store doesn't have is an error.
    fn judge_decision(&self, decision_id: Ulid, judgment: &Judgment, judged_at_ms: i64) -> Result<(), String>;
    /// A deployment's decisions, oldest first; only those on `mission` when it's named.
    fn decisions(&self, deployment_id: &str, mission: Option<&MissionId>) -> Result<Vec<DecisionRecord>, String>;

    /// A deployment's mission IDs, oldest first, without working out where each stands.
    fn mission_ids(&self, deployment_id: &str) -> Result<Vec<MissionId>, String> {
        Ok(self.mission_records(deployment_id)?.into_iter().map(|record| record.id).collect())
    }

    /// A deployment's missions, each with where it stands from its entries.
    fn missions(&self, deployment_id: &str) -> Result<Vec<Mission>, String> {
        let deployment_entries = self.all_entries(deployment_id)?;
        let records = self.mission_records(deployment_id)?;
        Ok(records
            .into_iter()
            .map(|MissionRecord { id, title, file }| {
                let mission_entries: Vec<Entry> = deployment_entries.iter().filter(|entry| entry.mission.as_ref() == Some(&id)).cloned().collect();
                let standing = mission_standing(&mission_entries);
                Mission { id, deployment: deployment_id.to_string(), title, file, status: standing.status, holder: standing.holder }
            })
            .collect())
    }

    fn mission(&self, deployment_id: &str, mission_id: &MissionId) -> Result<Mission, String> {
        self.missions(deployment_id)?
            .into_iter()
            .find(|mission| &mission.id == mission_id)
            .ok_or_else(|| format!("this deployment has no mission {}", mission_id.tail()))
    }

    fn entries(&self, deployment_id: &str, filter: &LogFilter) -> Result<Vec<Entry>, String> {
        Ok(entries_matching(self.all_entries(deployment_id)?, filter))
    }
}
