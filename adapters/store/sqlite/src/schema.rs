//! The tables a SQLite store keeps, and which version of them it's on.

/// Kept in the database's `user_version`. 1: missions are named by ULID, not
/// number. Tables added since (the action record, decisions) need no conversion, so
/// they don't move it.
pub const SCHEMA_VERSION: i64 = 1;

pub const SCHEMA: &str = "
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
-- The action record: every envelope in the order it was written. AUTOINCREMENT
-- so a forgotten envelope's place is never used again, which readers rely on.
-- `deployment` is the deployment whose record it is; the rest are the
-- envelope's own fields, for querying, beside the whole envelope as JSON.
CREATE TABLE IF NOT EXISTS envelopes (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    recorded_at_ms INTEGER NOT NULL,
    at_ms INTEGER NOT NULL,
    type TEXT NOT NULL,
    name TEXT NOT NULL,
    actor_kind TEXT NOT NULL,
    actor_machine TEXT,
    actor_deployment TEXT,
    actor_position TEXT,
    actor_via TEXT,
    deployment TEXT,
    subject_folder TEXT,
    subject_deployment TEXT,
    subject_mission TEXT,
    subject_part INTEGER,
    subject_position TEXT,
    cause TEXT,
    reply_to TEXT,
    envelope TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS envelopes_by_deployment ON envelopes(deployment, sequence);
CREATE INDEX IF NOT EXISTS envelopes_by_cause ON envelopes(cause);
CREATE INDEX IF NOT EXISTS envelopes_by_name ON envelopes(name, sequence);
-- Each decision made while running a mission, and how it turned out once
-- judged: the decision's fields for querying and export, beside it whole.
CREATE TABLE IF NOT EXISTS decisions (
    id TEXT PRIMARY KEY,
    at_ms INTEGER NOT NULL,
    deployment TEXT NOT NULL,
    mission TEXT,
    kind TEXT NOT NULL,
    decided_by_position TEXT NOT NULL,
    decided_by_operator TEXT NOT NULL,
    decided_by_harness TEXT,
    decided_by_model TEXT,
    options TEXT NOT NULL,
    choice TEXT NOT NULL,
    situation TEXT NOT NULL,
    text TEXT NOT NULL,
    decision TEXT NOT NULL,
    outcome TEXT,
    reason TEXT,
    evidence TEXT,
    judged_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS decisions_by_mission ON decisions(deployment, mission, at_ms);
CREATE INDEX IF NOT EXISTS decisions_by_kind ON decisions(kind, at_ms);
-- How far each reader of the record (a hook or an adapter) has handled it.
CREATE TABLE IF NOT EXISTS reader_places (
    reader TEXT PRIMARY KEY,
    sequence INTEGER NOT NULL,
    has_fallen_behind INTEGER NOT NULL DEFAULT 0
);
";
