//! Narrowing a deployment log down to what a reader asked for.

use std::collections::HashSet;

use legion_proto::{Entry, EntryKind, LogFilter};

fn passes_filter(entry: &Entry, filter: &LogFilter, answered_question_ids: &HashSet<i64>) -> bool {
    let is_on_mission = filter.mission.is_none_or(|mission| entry.mission == Some(mission));
    let involves_position = filter
        .position
        .as_ref()
        .is_none_or(|position| &entry.from == position || entry.to.as_ref() == Some(position));
    let is_wanted_kind = filter.kinds.as_ref().is_none_or(|kinds| kinds.contains(&entry.kind));
    let is_recent_enough = filter.since_ms.is_none_or(|since| entry.at_ms >= since);
    let waits_on_an_answer = matches!(entry.kind, EntryKind::Question | EntryKind::Decision);
    let is_open_question = waits_on_an_answer && !answered_question_ids.contains(&entry.id);
    let passes_open_question_filter = !filter.open_questions || is_open_question;
    is_on_mission && involves_position && is_wanted_kind && is_recent_enough && passes_open_question_filter
}

/// `entries` are the whole deployment's, oldest first, so every answer is in view.
pub fn entries_matching(entries: Vec<Entry>, filter: &LogFilter) -> Vec<Entry> {
    let answered_question_ids: HashSet<i64> = entries.iter().filter_map(|entry| entry.answers).collect();
    let mut matching: Vec<Entry> = entries.into_iter().filter(|entry| passes_filter(entry, filter, &answered_question_ids)).collect();
    if let Some(limit) = filter.limit {
        let older = matching.len().saturating_sub(limit as usize);
        matching.drain(..older);
    }
    matching
}

/// What the next operator on a mission is told happened: not the step-by-step
/// activity lines, which would crowd out the notes and handoffs it needs.
pub fn briefing_history(entries: Vec<Entry>) -> Vec<Entry> {
    entries.into_iter().filter(|entry| entry.kind != EntryKind::Activity).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64, kind: EntryKind, from: &str, to: Option<&str>, mission: Option<u32>, answers: Option<i64>) -> Entry {
        Entry { id, deployment: "r".into(), at_ms: id * 1000, mission, from: from.into(), to: to.map(String::from), kind, text: String::new(), answers }
    }

    fn sample_log() -> Vec<Entry> {
        vec![
            entry(1, EntryKind::Question, "builder", Some("human"), Some(1), None),
            entry(2, EntryKind::Question, "planner", Some("human"), Some(2), None),
            entry(3, EntryKind::Answer, "human", Some("builder"), Some(1), Some(1)),
            entry(4, EntryKind::Note, "reviewer", None, None, None),
        ]
    }

    fn ids(entries: &[Entry]) -> Vec<i64> {
        entries.iter().map(|entry| entry.id).collect()
    }

    #[test]
    fn no_filter_keeps_everything() {
        assert_eq!(ids(&entries_matching(sample_log(), &LogFilter::default())), vec![1, 2, 3, 4]);
    }

    #[test]
    fn by_mission() {
        let filter = LogFilter { mission: Some(1), ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![1, 3]);
    }

    #[test]
    fn a_briefings_history_has_no_activity_entries() {
        let log = vec![entry(1, EntryKind::Note, "builder", None, Some(1), None), entry(2, EntryKind::Activity, "builder", None, Some(1), None), entry(3, EntryKind::Handoff, "builder", Some("checker"), Some(1), None), entry(4, EntryKind::Activity, "builder", None, Some(1), None)];
        assert_eq!(ids(&briefing_history(log)), vec![1, 3]);
    }

    #[test]
    fn by_position_counts_both_ends() {
        let filter = LogFilter { position: Some("builder".into()), ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![1, 3]);
    }

    #[test]
    fn by_kind_and_time() {
        let filter = LogFilter { kinds: Some(vec![EntryKind::Question, EntryKind::Note]), since_ms: Some(2000), ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![2, 4]);
    }

    #[test]
    fn a_limit_keeps_the_newest_that_match() {
        let filter = LogFilter { limit: Some(2), ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![3, 4]);
        let filter = LogFilter { kinds: Some(vec![EntryKind::Question]), limit: Some(1), ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![2]);
        let filter = LogFilter { limit: Some(50), ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![1, 2, 3, 4]);
    }

    #[test]
    fn open_questions_leave_out_answered_ones() {
        let filter = LogFilter { open_questions: true, ..Default::default() };
        assert_eq!(ids(&entries_matching(sample_log(), &filter)), vec![2]);
    }

    #[test]
    fn open_questions_include_decisions_with_no_answer() {
        let log = [sample_log(), vec![entry(5, EntryKind::Decision, "builder", Some("human"), Some(1), None), entry(6, EntryKind::Decision, "planner", Some("human"), None, None), entry(7, EntryKind::Answer, "human", Some("planner"), None, Some(6))]].concat();
        let filter = LogFilter { open_questions: true, ..Default::default() };
        assert_eq!(ids(&entries_matching(log, &filter)), vec![2, 5]);
    }
}
