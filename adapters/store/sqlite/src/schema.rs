//! The tables a SQLite store keeps, and which version of them it's on.

/// Kept in the database's `user_version`. 1: missions are named by ULID, not number.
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
";
