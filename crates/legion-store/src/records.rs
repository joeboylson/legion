//! What a store keeps besides the wire types in legion-proto.

use legion_proto::{MissionId, Part};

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
