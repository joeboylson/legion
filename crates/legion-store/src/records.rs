//! What a store keeps besides the wire types in legion-proto.

use legion_proto::{Decision, Envelope, Judgment, MissionId, Part};
use ulid::Ulid;

/// A mission as stored, before its standing is worked out from the log.
#[derive(Clone, Debug, PartialEq)]
pub struct MissionRecord {
    pub id: MissionId,
    pub title: String,
    pub file: String,
}

/// A mission's own checkout of the repo, on its own branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    pub path: String,
    pub branch: String,
    /// The branch the mission started from, and where it stood then.
    pub base: String,
    pub base_commit: String,
    pub is_removed: bool,
}

/// A part of a split mission, with where it's worked.
#[derive(Clone, Debug, PartialEq)]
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

/// The place before the record's first envelope: reading after it reads it all.
pub const RECORD_START: i64 = 0;

/// An envelope as the action record keeps it, at its place: a number that
/// counts up in the order envelopes were written to the store and is never
/// used again. Envelope IDs can't order the record: clients on other
/// machines mint them from their own clocks.
#[derive(Clone, Debug)]
pub struct RecordedEnvelope {
    pub sequence: i64,
    pub envelope: Envelope,
}

/// What a store's record holds from one day, by when it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordDay {
    /// Days since 1970, UTC.
    pub day: i64,
    /// The place of the day's last envelope.
    pub last_sequence: i64,
    /// The size of the day's envelopes as JSON.
    pub byte_count: i64,
}

/// How far a reader of the record (a hook or an adapter) has handled it.
/// Kept in the store, so a restart picks up where it left off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderPlace {
    pub reader: String,
    /// The place of the last envelope it handled.
    pub sequence: i64,
    /// Envelopes it hadn't read yet were forgotten to keep the record to size.
    pub has_fallen_behind: bool,
}

/// A decision as a store keeps it: the `decision.made` event's ID and what
/// it was about, with how it turned out once judged.
#[derive(Clone, Debug, PartialEq)]
pub struct DecisionRecord {
    pub id: Ulid,
    pub at_ms: i64,
    pub deployment: String,
    pub mission: Option<MissionId>,
    pub decision: Decision,
    pub judgment: Option<Judgment>,
    pub judged_at_ms: Option<i64>,
}
