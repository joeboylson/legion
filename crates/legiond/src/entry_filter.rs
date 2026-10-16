//! Narrowing a deployment log down to what a reader needs.

use legion_proto::{Entry, EntryKind};

/// What the next operator on a mission is told happened: not the step-by-step
/// activity lines, which would crowd out the notes and handoffs it needs.
pub fn briefing_history(entries: Vec<Entry>) -> Vec<Entry> {
    entries.into_iter().filter(|entry| entry.kind != EntryKind::Activity).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::test_mission_id;

    fn entry(id: i64, kind: EntryKind) -> Entry {
        Entry { id, deployment: "r".into(), at_ms: id * 1000, mission: Some(test_mission_id(1)), from: "builder".into(), to: None, kind, text: String::new(), answers: None }
    }

    #[test]
    fn a_briefings_history_has_no_activity_entries() {
        let log = vec![entry(1, EntryKind::Note), entry(2, EntryKind::Activity), entry(3, EntryKind::Handoff), entry(4, EntryKind::Activity)];
        let ids: Vec<i64> = briefing_history(log).iter().map(|entry| entry.id).collect();
        assert_eq!(ids, vec![1, 3]);
    }
}
