//! A decision split into the columns it's queried and exported by, beside
//! the whole decision as JSON. Every adapter stores the same columns, so
//! they're worked out here once.

use legion_proto::{Decision, Judgment, JudgmentReason, MissionId};
use ulid::Ulid;

use crate::records::DecisionRecord;

pub struct DecisionColumns {
    pub id: String,
    pub at_ms: i64,
    pub deployment: String,
    pub mission: Option<String>,
    pub kind: &'static str,
    pub decided_by_position: String,
    pub decided_by_operator: String,
    pub decided_by_harness: Option<String>,
    pub decided_by_model: Option<String>,
    pub options: serde_json::Value,
    pub choice: String,
    pub situation: serde_json::Value,
    pub text: String,
    pub decision: serde_json::Value,
}

/// A decision's row as read back: the whole decision, and its judgment's
/// columns. The outcome follows from the reason, so it isn't read.
pub struct StoredDecision {
    pub id: String,
    pub at_ms: i64,
    pub deployment: String,
    pub mission: Option<String>,
    pub decision: serde_json::Value,
    pub reason: Option<String>,
    pub evidence: Option<String>,
    pub judged_at_ms: Option<i64>,
}

fn json_error(error: serde_json::Error) -> String {
    format!("decision as JSON: {error}")
}

fn ulid_from(text: &str) -> Result<Ulid, String> {
    Ulid::from_string(text).map_err(|error| format!("{text:?} isn't a ULID: {error}"))
}

fn reason_named(name: &str) -> Result<JudgmentReason, String> {
    serde_json::from_value(serde_json::Value::String(name.into())).map_err(json_error)
}

pub fn decision_columns(record: &DecisionRecord) -> Result<DecisionColumns, String> {
    let Decision { kind, decided_by, options, choice, situation, text } = &record.decision;
    Ok(DecisionColumns {
        id: record.id.to_string(),
        at_ms: record.at_ms,
        deployment: record.deployment.clone(),
        mission: record.mission.clone().map(String::from),
        kind: kind.as_str(),
        decided_by_position: decided_by.position.clone(),
        decided_by_operator: decided_by.operator.clone(),
        decided_by_harness: decided_by.harness.clone(),
        decided_by_model: decided_by.model.clone(),
        options: serde_json::to_value(options).map_err(json_error)?,
        choice: choice.clone(),
        situation: serde_json::to_value(situation).map_err(json_error)?,
        text: text.clone(),
        decision: serde_json::to_value(&record.decision).map_err(json_error)?,
    })
}

/// A decision read back from its row.
pub fn decision_record(stored: StoredDecision) -> Result<DecisionRecord, String> {
    let judgment = match (stored.reason.as_deref(), stored.evidence.as_deref()) {
        (Some(reason), Some(evidence)) => Some(Judgment::new(reason_named(reason)?, ulid_from(evidence)?)),
        _ => None,
    };
    Ok(DecisionRecord {
        id: ulid_from(&stored.id)?,
        at_ms: stored.at_ms,
        deployment: stored.deployment,
        mission: stored.mission.map(MissionId::new),
        decision: serde_json::from_value(stored.decision).map_err(json_error)?,
        judgment,
        judged_at_ms: stored.judged_at_ms,
    })
}
