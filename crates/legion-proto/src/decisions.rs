//! Decision records: a choice made while running a mission, as fields, and
//! later whether it held. Kept so small local models can be trained on what
//! was decided, in what situation, and how it turned out.

use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// What kind of choice it was.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    /// An operator saying who works on the mission next, `done` included.
    Handoff,
}

impl DecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DecisionKind::Handoff => "handoff",
        }
    }
}

/// Who chose, and with which model, so training knows whose choice it learns from.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Decider {
    pub position: String,
    pub operator: String,
    /// What runs the session: `claude` or `opencode`.
    pub harness: Option<String>,
    pub model: Option<String>,
}

/// One choice there was: a pipeline's condition and where it sends the work.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct DecisionOption {
    pub condition: String,
    pub next: String,
}

/// What a handoff was decided in.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HandoffSituation {
    pub pipeline: String,
    pub mission_title: String,
    /// How many times this operator had handed this mission on before.
    pub round: u32,
    /// Since the mission last came to this operator or its session started
    /// on it, whichever was later; or since the mission was added.
    pub seconds_on_step: Option<u64>,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub kind: DecisionKind,
    pub decided_by: Decider,
    /// Empty when the pipeline sets no choices for the operator.
    pub options: Vec<DecisionOption>,
    pub choice: String,
    pub situation: HandoffSituation,
    /// The note that went with it.
    pub text: String,
}

#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOutcome {
    Held,
    Overturned,
}

impl DecisionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            DecisionOutcome::Held => "held",
            DecisionOutcome::Overturned => "overturned",
        }
    }
}

/// What showed how a decision turned out.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JudgmentReason {
    /// The one it went to moved it on.
    PassedOn,
    /// The one it went to sent it straight back.
    SentBack,
    /// The mission made it onto the base branch.
    MissionFinished,
}

impl JudgmentReason {
    pub fn as_str(self) -> &'static str {
        match self {
            JudgmentReason::PassedOn => "passed_on",
            JudgmentReason::SentBack => "sent_back",
            JudgmentReason::MissionFinished => "mission_finished",
        }
    }

    pub fn outcome(self) -> DecisionOutcome {
        match self {
            JudgmentReason::PassedOn | JudgmentReason::MissionFinished => DecisionOutcome::Held,
            JudgmentReason::SentBack => DecisionOutcome::Overturned,
        }
    }
}

/// How a decision turned out. A later judgment replaces an earlier one.
#[cfg_attr(feature = "typescript", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judgment {
    pub outcome: DecisionOutcome,
    pub reason: JudgmentReason,
    /// The action that showed it.
    #[cfg_attr(feature = "typescript", ts(type = "string"))]
    pub evidence: Ulid,
}

impl Judgment {
    pub fn new(reason: JudgmentReason, evidence: Ulid) -> Judgment {
        Judgment { outcome: reason.outcome(), reason, evidence }
    }
}
