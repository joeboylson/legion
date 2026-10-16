//! The tables a Postgres store keeps, in a schema of their own, and which
//! version of them it's on.

/// Legion's tables live here, apart from `public` and the host's own schemas.
pub const LEGION_SCHEMA: &str = "legion";

/// Kept in `schema_version`. 1: the first. Tables added since (the action
/// record) need no conversion, so they don't move it: a legiond from before
/// them still opens the schema.
pub const SCHEMA_VERSION: i32 = 1;

/// Postgres's limit on a name.
const MAX_SCHEMA_NAME_LENGTH: usize = 63;

/// Run with the search path already on the store's schema. Each function
/// keeps that path, so a trigger finds its tables whoever fires it.
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);
-- Many stores share the database; each deployment is kept by one of them.
CREATE TABLE IF NOT EXISTS deployments (
    id TEXT PRIMARY KEY,
    store TEXT NOT NULL,
    name TEXT NOT NULL,
    pipeline TEXT NOT NULL,
    started_ms BIGINT NOT NULL,
    closed_ms BIGINT
);
CREATE INDEX IF NOT EXISTS deployments_by_store ON deployments(store, started_ms);
-- Sorted byte by byte, as SQLite does, not by the database's language.
CREATE TABLE IF NOT EXISTS missions (
    id TEXT COLLATE "C" PRIMARY KEY,
    deployment TEXT NOT NULL REFERENCES deployments(id),
    title TEXT NOT NULL,
    file TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS missions_by_deployment ON missions(deployment, id);
-- One sequence numbers every deployment's entries: an ID only has to be unique and count up.
CREATE TABLE IF NOT EXISTS entries (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    deployment TEXT NOT NULL REFERENCES deployments(id),
    at_ms BIGINT NOT NULL,
    mission TEXT,
    from_position TEXT NOT NULL,
    to_position TEXT,
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    answers BIGINT
);
CREATE INDEX IF NOT EXISTS entries_by_deployment ON entries(deployment, id);
CREATE INDEX IF NOT EXISTS entries_by_kind ON entries(kind, id);
CREATE OR REPLACE FUNCTION refuse_changing_an_entry() RETURNS trigger LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN RAISE EXCEPTION 'deployment log entries never change'; END $$;
CREATE OR REPLACE TRIGGER entries_never_change BEFORE UPDATE ON entries
    FOR EACH ROW EXECUTE FUNCTION refuse_changing_an_entry();
-- A log only goes as a whole, with its deployment, once that's closed.
CREATE OR REPLACE FUNCTION refuse_removing_an_open_deployments_entry() RETURNS trigger LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
    IF (SELECT closed_ms FROM deployments WHERE id = OLD.deployment) IS NULL THEN
        RAISE EXCEPTION 'deployment log entries are only removed with their closed deployment';
    END IF;
    RETURN OLD;
END $$;
CREATE OR REPLACE TRIGGER entries_removed_only_when_closed BEFORE DELETE ON entries
    FOR EACH ROW EXECUTE FUNCTION refuse_removing_an_open_deployments_entry();
CREATE OR REPLACE FUNCTION refuse_emptying_the_log() RETURNS trigger LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN RAISE EXCEPTION 'deployment log entries are only removed with their closed deployment'; END $$;
CREATE OR REPLACE TRIGGER entries_never_truncated BEFORE TRUNCATE ON entries
    FOR EACH STATEMENT EXECUTE FUNCTION refuse_emptying_the_log();
-- Which entries have been handed to a session. Not part of the log.
CREATE TABLE IF NOT EXISTS delivered_entries (entry BIGINT PRIMARY KEY);
-- Each mission's own checkout of the repo, on its own branch.
CREATE TABLE IF NOT EXISTS worktrees (
    mission TEXT PRIMARY KEY REFERENCES missions(id),
    path TEXT NOT NULL,
    branch TEXT NOT NULL,
    base TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    is_removed BOOLEAN NOT NULL DEFAULT FALSE
);
-- The parts a mission's step was split into, each in its own checkout.
CREATE TABLE IF NOT EXISTS parts (
    mission TEXT NOT NULL REFERENCES missions(id),
    number BIGINT NOT NULL,
    brief TEXT NOT NULL,
    path TEXT NOT NULL,
    branch TEXT NOT NULL,
    is_merged BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (mission, number)
);
-- The sessions running now, so they come back under the same names after
-- legiond restarts. Not part of the log.
CREATE TABLE IF NOT EXISTS running_sessions (
    deployment TEXT NOT NULL,
    position TEXT COLLATE "C" NOT NULL,
    mission TEXT,
    part BIGINT,
    session_id TEXT NOT NULL,
    PRIMARY KEY (deployment, position)
);
-- The action record: every envelope each store keeps, in the order it was
-- written. One identity numbers every store's: a place only has to count up
-- within a store, and is never used again. `deployment` is the deployment
-- whose record it is; the rest are the envelope's own fields, for querying,
-- beside the whole envelope.
CREATE TABLE IF NOT EXISTS envelopes (
    sequence BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    store TEXT NOT NULL,
    id TEXT NOT NULL,
    recorded_at_ms BIGINT NOT NULL,
    at_ms BIGINT NOT NULL,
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
    subject_part BIGINT,
    subject_position TEXT,
    cause TEXT,
    reply_to TEXT,
    envelope JSONB NOT NULL,
    UNIQUE (store, id)
);
CREATE INDEX IF NOT EXISTS envelopes_by_store ON envelopes(store, sequence);
CREATE INDEX IF NOT EXISTS envelopes_by_deployment ON envelopes(deployment, sequence);
CREATE INDEX IF NOT EXISTS envelopes_by_cause ON envelopes(cause);
CREATE INDEX IF NOT EXISTS envelopes_by_name ON envelopes(store, name, sequence);
-- Each decision made while running a mission, and how it turned out once
-- judged: the decision's fields for querying and export, beside it whole.
CREATE TABLE IF NOT EXISTS decisions (
    store TEXT NOT NULL,
    id TEXT NOT NULL,
    at_ms BIGINT NOT NULL,
    deployment TEXT NOT NULL,
    mission TEXT,
    kind TEXT NOT NULL,
    decided_by_position TEXT NOT NULL,
    decided_by_operator TEXT NOT NULL,
    decided_by_harness TEXT,
    decided_by_model TEXT,
    options JSONB NOT NULL,
    choice TEXT NOT NULL,
    situation JSONB NOT NULL,
    text TEXT NOT NULL,
    decision JSONB NOT NULL,
    outcome TEXT,
    reason TEXT,
    evidence TEXT,
    judged_at_ms BIGINT,
    PRIMARY KEY (store, id)
);
CREATE INDEX IF NOT EXISTS decisions_by_mission ON decisions(deployment, mission, at_ms);
CREATE INDEX IF NOT EXISTS decisions_by_kind ON decisions(kind, at_ms);
-- How far each reader of a store's record (a hook or an adapter) has handled it.
CREATE TABLE IF NOT EXISTS reader_places (
    store TEXT NOT NULL,
    reader TEXT COLLATE "C" NOT NULL,
    sequence BIGINT NOT NULL,
    has_fallen_behind BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (store, reader)
);
"#;

/// A schema's name goes into SQL as it is, so only a plain lowercase name is taken.
pub fn checked_schema_name(name: &str) -> Result<&str, String> {
    let is_plain_character = |character: char| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_';
    let starts_with_a_letter = name.starts_with(|character: char| character.is_ascii_lowercase() || character == '_');
    let is_plain_name = starts_with_a_letter && name.len() <= MAX_SCHEMA_NAME_LENGTH && name.chars().all(is_plain_character);
    if !is_plain_name {
        return Err(format!("postgres schema {name:?}: use lowercase letters, digits and _, starting with a letter, at most {MAX_SCHEMA_NAME_LENGTH} long"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_lowercase_schema_name_is_taken() {
        assert_eq!(checked_schema_name(LEGION_SCHEMA), Ok(LEGION_SCHEMA));
        assert_eq!(checked_schema_name("legion_test_1"), Ok("legion_test_1"));
        let refused = ["", "Legion", "1legion", "legion; DROP SCHEMA public", "legion-test", "\"legion\""];
        assert!(refused.iter().all(|name| checked_schema_name(name).is_err()));
        assert!(checked_schema_name(&"a".repeat(MAX_SCHEMA_NAME_LENGTH + 1)).is_err());
    }
}
