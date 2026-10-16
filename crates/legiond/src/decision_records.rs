//! Decision records: when an operator hands a mission on (or says it's
//! done), the choice it made, the choices it had, and what it was decided
//! in, go out as a `decision.made` event. When the one it went to moves the
//! mission on, sends it back, or the mission finishes, a `decision.judged`
//! event says whether it held. The record writer keeps both in the store.

use legion_proto::{
    Decider, Decision, DecisionKind, DecisionOption, Entry, EntryKind, EventBody, HandoffSituation, Judgment, JudgmentReason, LogFilter, Subject, HUMAN, LEGION,
};
use legion_store::DecisionRecord;
use ulid::Ulid;

use crate::{
    daemon::Daemon,
    door::Cause,
    naming::operator_of_position,
    setup::{read_pipeline, Pipeline},
};

const DONE_CHOICE: &str = "done";
const MILLISECONDS_PER_SECOND: i64 = 1000;

/// Who a choice sends the work to: `checker, reviewer` is two.
fn targets(choice: &str) -> impl Iterator<Item = &str> {
    choice.split(',').map(str::trim)
}

/// What a handoff or done entry chose, and the note that went with it.
/// Legion's and the admin's own entries aren't an operator's decision.
pub fn handoff_choice(entry: &Entry) -> Option<(String, String)> {
    if entry.from == HUMAN || entry.from == LEGION {
        return None;
    }
    match entry.kind {
        EntryKind::Handoff => {
            let handed = entry.text.strip_prefix("→ ")?;
            let (next, note) = handed.split_once(": ").unwrap_or((handed, ""));
            Some((next.trim().to_string(), note.to_string()))
        }
        EntryKind::Done => Some((DONE_CHOICE.to_string(), entry.text.clone())),
        _ => None,
    }
}

/// How the entry shows the mission's still-open decisions turned out.
pub fn judgments(entry: &Entry, choice: Option<&str>, decisions: &[DecisionRecord]) -> Vec<(Ulid, JudgmentReason)> {
    let open = decisions.iter().filter(|record| record.judgment.is_none());
    match (entry.kind, choice) {
        (EntryKind::Finished, _) => open.map(|record| (record.id, JudgmentReason::MissionFinished)).collect(),
        (_, Some(choice)) => {
            let operator = operator_of_position(&entry.from);
            open.filter(|record| targets(&record.decision.choice).any(|target| target == operator))
                .map(|record| {
                    let is_sent_back = targets(choice).any(|target| target == record.decision.decided_by.operator);
                    (record.id, if is_sent_back { JudgmentReason::SentBack } else { JudgmentReason::PassedOn })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The choices the pipeline gives an operator.
pub fn pipeline_options(pipeline: &Pipeline, operator: &str) -> Vec<DecisionOption> {
    pipeline
        .decisions
        .get(operator)
        .map(|decisions| decisions.iter().map(|decision| DecisionOption { condition: decision.condition.clone(), next: decision.next.targets().join(", ") }).collect())
        .unwrap_or_default()
}

/// How many times the operator had handed the mission on before, and how
/// long they've been on this step, from its log: since the work last came
/// to them or their session started on it, whichever was later, so waiting
/// for a session doesn't count; or since the mission was added.
pub fn handoff_situation(pipeline: &str, mission_title: &str, entry: &Entry, history: &[Entry]) -> HandoffSituation {
    let operator = operator_of_position(&entry.from);
    let earlier: Vec<&Entry> = history.iter().filter(|past| past.id < entry.id).collect();
    let is_operators_handoff = |past: &&&Entry| handoff_choice(past).is_some() && operator_of_position(&past.from) == operator;
    let round = earlier.iter().filter(is_operators_handoff).count();
    let is_step_start = |past: &&&Entry| {
        let came_to_operator = handoff_choice(past).is_some_and(|(choice, _)| targets(&choice).any(|target| target == operator));
        let operator_started = past.kind == EntryKind::SessionStarted && operator_of_position(&past.from) == operator;
        came_to_operator || operator_started
    };
    let step_started = earlier.iter().rev().find(is_step_start).or(earlier.first()).map(|start| start.at_ms);
    HandoffSituation {
        pipeline: pipeline.into(),
        mission_title: mission_title.into(),
        round: u32::try_from(round).unwrap_or(u32::MAX),
        seconds_on_step: step_started.and_then(|started| u64::try_from((entry.at_ms - started) / MILLISECONDS_PER_SECOND).ok()),
    }
}

/// What deciding and judging an entry asks for.
struct DecisionFacts {
    made: Option<Decision>,
    judged: Vec<(Ulid, JudgmentReason)>,
}

impl Daemon {
    /// Sends the decision an entry made, and how it shows earlier ones turned
    /// out. A record that can't be made is said in legiond's output; the entry stands.
    pub fn record_decisions(&self, cause: Cause, entry: &Entry, entry_event: Ulid) {
        let is_deciding = matches!(entry.kind, EntryKind::Handoff | EntryKind::Done | EntryKind::Finished);
        let Some(mission) = entry.mission.clone().filter(|_| is_deciding) else { return };
        let facts = match self.decision_facts(entry) {
            Ok(facts) => facts,
            Err(error) => return eprintln!("{LEGION}d: couldn't record the decision in entry {}: {error}", entry.id),
        };
        let subject = Subject { deployment: Some(entry.deployment.clone()), mission: Some(mission.into()), ..Subject::default() };
        if let Some(decision) = facts.made {
            self.events.send(EventBody::DecisionMade { decision }, subject.clone(), Some(cause.id()));
        }
        facts.judged.into_iter().for_each(|(decision_id, reason)| {
            self.events.send(EventBody::DecisionJudged { judgment: Judgment::new(reason, entry_event) }, subject.clone(), Some(decision_id));
        });
    }

    fn decision_facts(&self, entry: &Entry) -> Result<DecisionFacts, String> {
        let state = self.state.lock().unwrap();
        let (folder_index, deployment) = state.find_deployment(&entry.deployment)?;
        let store = state.folders[folder_index].store(&deployment.id)?;
        let mission_id = entry.mission.as_ref().ok_or("the entry is on no mission")?;
        let choice = handoff_choice(entry);
        let judged = judgments(entry, choice.as_ref().map(|(choice, _)| choice.as_str()), &store.decisions(&deployment.id, Some(mission_id))?);
        let Some((choice, text)) = choice else { return Ok(DecisionFacts { made: None, judged }) };
        let mission = store.mission(&deployment.id, mission_id)?;
        let history = store.entries(&deployment.id, &LogFilter { mission: Some(mission_id.as_str().into()), ..LogFilter::default() })?;
        let operator = operator_of_position(&entry.from);
        // A pipeline that no longer reads gives the decision no options, not no record.
        let options = read_pipeline(&state.folders[folder_index].path, &deployment.pipeline).map(|(pipeline, _)| pipeline_options(&pipeline, operator)).unwrap_or_default();
        let session = state.sessions.values().find(|session| session.deployment == deployment.id && session.position == entry.from);
        let decided_by = Decider {
            position: entry.from.clone(),
            operator: operator.into(),
            harness: session.map(|session| if session.server.is_some() { "opencode" } else { "claude" }.into()),
            model: session.and_then(|session| session.model.clone()),
        };
        let situation = handoff_situation(&deployment.pipeline, &mission.title, entry, &history);
        Ok(DecisionFacts { made: Some(Decision { kind: DecisionKind::Handoff, decided_by, options, choice, situation, text }), judged })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::test_mission_id;
    use legion_proto::{DecisionOutcome, Judgment};

    fn entry(id: i64, from: &str, kind: EntryKind, text: &str) -> Entry {
        Entry { id, deployment: "d".into(), at_ms: id * 60 * MILLISECONDS_PER_SECOND, mission: Some(test_mission_id(1)), from: from.into(), to: None, kind, text: text.into(), answers: None }
    }

    fn decided(id: u128, by: &str, choice: &str) -> DecisionRecord {
        let decided_by = Decider { position: by.into(), operator: operator_of_position(by).into(), harness: None, model: None };
        let situation = HandoffSituation { pipeline: "feature".into(), mission_title: "t".into(), round: 0, seconds_on_step: None };
        let decision = Decision { kind: DecisionKind::Handoff, decided_by, options: vec![], choice: choice.into(), situation, text: String::new() };
        DecisionRecord { id: Ulid(id), at_ms: 0, deployment: "d".into(), mission: Some(test_mission_id(1)), decision, judgment: None, judged_at_ms: None }
    }

    #[test]
    fn a_handoff_chooses_who_it_names() {
        assert_eq!(handoff_choice(&entry(1, "builder", EntryKind::Handoff, "→ checker, reviewer: built")), Some(("checker, reviewer".into(), "built".into())));
        assert_eq!(handoff_choice(&entry(1, "builder-2", EntryKind::Done, "all in")), Some(("done".into(), "all in".into())));
        assert_eq!(handoff_choice(&entry(1, HUMAN, EntryKind::Done, "marked done")), None);
        assert_eq!(handoff_choice(&entry(1, "builder", EntryKind::Note, "→ x: y")), None);
    }

    #[test]
    fn moving_the_work_on_holds_the_decision_that_sent_it() {
        let open = [decided(1, "planner", "builder"), decided(2, "builder", "reviewer")];
        let reviewer_passes = entry(5, "reviewer", EntryKind::Handoff, "→ done: fine");
        assert_eq!(judgments(&reviewer_passes, Some("done"), &open), vec![(Ulid(2), JudgmentReason::PassedOn)]);
    }

    #[test]
    fn sending_the_work_back_overturns_the_decision() {
        let open = [decided(2, "builder-2", "checker, reviewer")];
        let reviewer_returns = entry(5, "reviewer", EntryKind::Handoff, "→ builder: missing tests");
        assert_eq!(judgments(&reviewer_returns, Some("builder"), &open), vec![(Ulid(2), JudgmentReason::SentBack)]);
    }

    #[test]
    fn finishing_the_mission_holds_every_open_decision_only() {
        let judged = DecisionRecord { judgment: Some(Judgment::new(JudgmentReason::SentBack, Ulid(9))), ..decided(1, "planner", "builder") };
        let finished = entry(9, LEGION, EntryKind::Finished, "main moved up");
        let reasons = judgments(&finished, None, &[judged, decided(2, "builder", "done")]);
        assert_eq!(reasons, vec![(Ulid(2), JudgmentReason::MissionFinished)]);
        assert_eq!(reasons[0].1.outcome(), DecisionOutcome::Held);
    }

    #[test]
    fn the_situation_counts_rounds_and_time_since_the_work_came() {
        let history = [
            entry(1, HUMAN, EntryKind::MissionAdded, "Add a hello file"),
            entry(2, "planner", EntryKind::SessionStarted, "planner started"),
            entry(3, "planner", EntryKind::Handoff, "→ builder: plan"),
            entry(4, "builder", EntryKind::SessionStarted, "builder started"),
            entry(10, "builder", EntryKind::Handoff, "→ reviewer: built"),
            entry(12, "reviewer", EntryKind::Handoff, "→ builder: fix"),
        ];
        let now = entry(20, "builder", EntryKind::Handoff, "→ reviewer: fixed");
        let situation = handoff_situation("feature", "Add a hello file", &now, &history);
        assert_eq!((situation.round, situation.seconds_on_step), (1, Some(8 * 60)));
        let planner = handoff_situation("feature", "t", &history[2], &history);
        assert_eq!((planner.round, planner.seconds_on_step), (0, Some(60)), "waiting for the planner's session doesn't count");
        let builder = handoff_situation("feature", "t", &history[4], &history);
        assert_eq!(builder.seconds_on_step, Some(6 * 60), "the session started after the work came");
    }
}
