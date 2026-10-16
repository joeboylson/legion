//! Envelopes go in the action record whole, but anything in them that looks
//! like a secret (a key, a token, a password) is replaced with a marker
//! naming what it was first. Only the text of string values changes, so a
//! scrubbed envelope is still the same kind of envelope.

use std::sync::LazyLock;

use legion_proto::Envelope;
use regex::{Captures, Regex};

/// What a secret looks like, and what its marker calls it. The text a
/// pattern names `kept_before` or `kept_after` stays, so `password=` and a
/// connection string's user and host still read.
struct SecretPattern {
    kind: &'static str,
    pattern: &'static str,
}

const KEPT_BEFORE: &str = "kept_before";
const KEPT_AFTER: &str = "kept_after";

const PRIVATE_KEY_BLOCK: SecretPattern = SecretPattern { kind: "private key", pattern: r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----" };
const ANTHROPIC_KEY: SecretPattern = SecretPattern { kind: "anthropic key", pattern: r"\bsk-ant-[A-Za-z0-9_-]{16,}" };
const API_KEY: SecretPattern = SecretPattern { kind: "api key", pattern: r"\bsk-[A-Za-z0-9_-]{20,}" };
const GITHUB_TOKEN: SecretPattern = SecretPattern { kind: "github token", pattern: r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})" };
const AWS_ACCESS_KEY: SecretPattern = SecretPattern { kind: "aws key", pattern: r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b" };
const SLACK_TOKEN: SecretPattern = SecretPattern { kind: "slack token", pattern: r"\bxox[abposr]-[A-Za-z0-9-]{10,}" };
const JSON_WEB_TOKEN: SecretPattern = SecretPattern { kind: "jwt", pattern: r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}" };
const BEARER_TOKEN: SecretPattern = SecretPattern { kind: "bearer token", pattern: r"(?i)(?P<kept_before>\bbearer\s+)[A-Za-z0-9._~+/=-]{12,}" };
const CONNECTION_STRING_PASSWORD: SecretPattern =
    SecretPattern { kind: "password", pattern: r"(?P<kept_before>\b[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]+:)[^\s@/]+(?P<kept_after>@)" };
/// `password=…`, `api_key: "…"` and the like. A value starting with `[` is
/// left, so a marker another pattern put there isn't scrubbed again.
const SECRET_ASSIGNMENT: SecretPattern = SecretPattern {
    kind: "secret",
    pattern: r#"(?i)(?P<kept_before>\b(?:password|passwd|pwd|secret|api[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret|aws_secret_access_key)["']?\s*[=:]\s*["']?)[^\s"'&;,\[][^\s"'&;,]*"#,
};

/// In order: a pattern that's part of a wider one comes after it, so an
/// Anthropic key is called one rather than a plain API key.
const SECRET_PATTERNS: [SecretPattern; 10] =
    [PRIVATE_KEY_BLOCK, ANTHROPIC_KEY, API_KEY, GITHUB_TOKEN, AWS_ACCESS_KEY, SLACK_TOKEN, JSON_WEB_TOKEN, BEARER_TOKEN, CONNECTION_STRING_PASSWORD, SECRET_ASSIGNMENT];

static COMPILED_PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    SECRET_PATTERNS.iter().map(|secret| (secret.kind, Regex::new(secret.pattern).expect("the secret patterns are valid"))).collect()
});

fn marker(kind: &str) -> String {
    format!("[scrubbed: {kind}]")
}

fn kept_part<'text>(captures: &Captures<'text>, name: &str) -> &'text str {
    captures.name(name).map_or("", |kept| kept.as_str())
}

pub fn scrubbed_text(text: &str) -> String {
    COMPILED_PATTERNS.iter().fold(text.to_string(), |scrubbed, (kind, pattern)| {
        let replace = |captures: &Captures| format!("{}{}{}", kept_part(captures, KEPT_BEFORE), marker(kind), kept_part(captures, KEPT_AFTER));
        pattern.replace_all(&scrubbed, replace).into_owned()
    })
}

fn scrubbed_json(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) => serde_json::Value::String(scrubbed_text(&text)),
        serde_json::Value::Array(items) => serde_json::Value::Array(items.into_iter().map(scrubbed_json).collect()),
        serde_json::Value::Object(fields) => serde_json::Value::Object(fields.into_iter().map(|(name, field)| (name, scrubbed_json(field))).collect()),
        plain => plain,
    }
}

/// Fails rather than hand back something that isn't an envelope any more.
pub fn scrubbed_envelope(envelope: &Envelope) -> Result<Envelope, String> {
    let json = serde_json::to_value(envelope).map_err(|error| format!("envelope as JSON: {error}"))?;
    serde_json::from_value(scrubbed_json(json)).map_err(|error| format!("a scrubbed envelope no longer reads as one: {error}"))
}

#[cfg(test)]
mod tests {
    use legion_proto::{Action, Actor, Body, EntryKind, Subject, Via};

    use super::*;

    const ANTHROPIC_KEY_EXAMPLE: &str = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
    const GIT_SHA: &str = "3f2a9c1e5b7d4a6f8e0c2b4d6f8a0c2e4b6d8f0a";
    const ULID_TEXT: &str = "01JA2B3C4D5E6F7G8H9JKMNPQR";

    fn is_scrubbed_as(text: &str, kind: &str) -> bool {
        scrubbed_text(text).contains(&marker(kind))
    }

    #[test]
    fn each_kind_of_secret_is_scrubbed() {
        let examples = [
            ("-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----", "private key"),
            (ANTHROPIC_KEY_EXAMPLE, "anthropic key"),
            ("OPENAI=sk-proj-AbCdEfGhIjKlMnOpQrStUv", "api key"),
            ("ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789", "github token"),
            ("github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz", "github token"),
            ("AKIAIOSFODNN7EXAMPLE", "aws key"),
            ("xoxb-1234567890-abcdefghij", "slack token"),
            ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U", "jwt"),
            ("Authorization: Bearer abcdef123456.ghijkl", "bearer token"),
            ("postgres://legion:hunter2hunter2@db.example.com:5432/legion", "password"),
            ("password=hunter2", "secret"),
            ("aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "secret"),
            (r#"{"api_key": "abc123def456"}"#, "secret"),
        ];
        examples.iter().for_each(|(text, kind)| assert!(is_scrubbed_as(text, kind), "{text:?} as {kind}: {}", scrubbed_text(text)));
    }

    #[test]
    fn what_says_where_a_secret_was_is_kept() {
        assert_eq!(scrubbed_text("postgres://legion:hunter2@db:5432/x"), "postgres://legion:[scrubbed: password]@db:5432/x");
        assert_eq!(scrubbed_text("export PASSWORD=hunter2 && go"), "export PASSWORD=[scrubbed: secret] && go");
        assert_eq!(scrubbed_text("curl -H 'Authorization: Bearer abcdefghijklmnop'"), "curl -H 'Authorization: Bearer [scrubbed: bearer token]'");
        assert_eq!(scrubbed_text(&format!("key {ANTHROPIC_KEY_EXAMPLE} here")), "key [scrubbed: anthropic key] here");
    }

    #[test]
    fn a_secret_inside_another_patterns_value_is_scrubbed_once() {
        assert_eq!(scrubbed_text(&format!("password={ANTHROPIC_KEY_EXAMPLE}")), "password=[scrubbed: anthropic key]");
        let once = scrubbed_text("token: Bearer abcdefghijklmnop, password=hunter2");
        assert_eq!(scrubbed_text(&once), once, "scrubbing again changes nothing");
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        let ordinary = [
            ULID_TEXT,
            "mission 01JA2B3C4D5E6F7G8H9JBNCD7Q, mission/BNCD7Q",
            GIT_SHA,
            "/Users/joe/@/1_Projects/agent_orchestration/legion-adapters/crates/legiond/src/door.rs",
            "/tmp/desk-organizer-application-files/task-runner-for-everyone.txt",
            "Reset the password before the review; the secret is in the vault.",
            "Bearer of bad news",
            "https://github.com/anthropics/legion/pull/42",
            "context: 42% of 200k tokens",
        ];
        ordinary.iter().for_each(|text| assert_eq!(scrubbed_text(text), *text));
    }

    #[test]
    fn an_envelope_keeps_its_shape_with_nested_secrets_scrubbed() {
        let typed = Action::SessionInput { text: format!("export ANTHROPIC_API_KEY={ANTHROPIC_KEY_EXAMPLE}") };
        let envelope = Envelope { cause: Some(ULID_TEXT.parse().unwrap()), ..Envelope::new(Actor::from_caller(None, Via::App), Subject::in_deployment("d").at_position("builder"), Body::Action(typed)) };
        let scrubbed = scrubbed_envelope(&envelope).unwrap();
        assert!(matches!(&scrubbed.body, Body::Action(Action::SessionInput { text }) if text == "export ANTHROPIC_API_KEY=[scrubbed: anthropic key]"), "{scrubbed:?}");
        assert_eq!((scrubbed.id, scrubbed.cause, scrubbed.subject.clone()), (envelope.id, envelope.cause, envelope.subject.clone()));

        let posted = Action::EntryPost { kind: EntryKind::Note, to: Some("reviewer".into()), text: "ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789".into(), answers: None };
        let note = Envelope::new(Actor::from_caller(None, Via::Cli), Subject::in_deployment("d"), Body::Action(posted));
        let scrubbed_note = serde_json::to_value(scrubbed_envelope(&note).unwrap()).unwrap();
        assert_eq!(scrubbed_note["data"]["text"], "[scrubbed: github token]");
        assert_eq!(scrubbed_note["data"]["to"], "reviewer");
    }
}
