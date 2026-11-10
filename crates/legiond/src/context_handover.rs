//! Handing over a full conversation. Once a session's conversation passes its
//! clearAt percentage and a turn ends, Legion asks it to write a handoff note.
//! When that turn ends, Legion starts the position again with a fresh
//! conversation, which reads the note. A note the session writes itself keeps
//! what matters; Claude Code's own summary is a guess at that.

use legion_proto::{Entry, EntryKind, COMMANDER};

use crate::constants::{AUTOCOMPACT_PERCENT_CAP, AUTOCOMPACT_POINTS_PAST_CLEAR_AT};

/// Where a session is in handing over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HandoverPhase {
    #[default]
    Working,
    /// Asked for a handoff note; starts again when this turn ends.
    NoteAsked,
    /// Ending, to be started again.
    Restarting,
}

/// What Legion does next.
#[derive(Debug, PartialEq, Eq)]
pub enum HandoverAction {
    AskForNote { percent: u8, clear_at: u8 },
    Restart,
}

/// The step taken when one of the session's turns ends. `clear_at` is None
/// for a position that never clears. A position with nothing to hand over
/// (an operator with no mission) carries on: it clears once it has one again.
pub fn on_turn_end(phase: HandoverPhase, percent: Option<u8>, clear_at: Option<u8>, has_work: bool) -> (HandoverPhase, Option<HandoverAction>) {
    match phase {
        HandoverPhase::NoteAsked => (HandoverPhase::Restarting, Some(HandoverAction::Restart)),
        HandoverPhase::Restarting => (phase, None),
        HandoverPhase::Working => match (percent, clear_at) {
            (Some(percent), Some(clear_at)) if has_work && percent >= clear_at => {
                (HandoverPhase::NoteAsked, Some(HandoverAction::AskForNote { percent, clear_at }))
            }
            _ => (phase, None),
        },
    }
}

/// Where Claude Code summarizes a conversation itself, as a backstop for one
/// that doesn't hand over at clearAt.
pub fn autocompact_percent(clear_at: u8) -> u8 {
    clear_at.saturating_add(AUTOCOMPACT_POINTS_PAST_CLEAR_AT).min(AUTOCOMPACT_PERCENT_CAP)
}

fn note_instruction(position: &str, mission: Option<u32>) -> String {
    match (position, mission) {
        (COMMANDER, _) => "add a note to the deployment log with the note tool".to_string(),
        (_, Some(number)) => format!("add a note to mission {number} with the note tool"),
        (_, None) => "add a note with the note tool".to_string(),
    }
}

fn percent_full(percent: u8, clear_at: u8) -> String {
    format!("Your conversation is {percent}% full; this squad clears it at {clear_at}%.")
}

/// What the session is asked to do before it's started again.
pub fn note_request(position: &str, mission: Option<u32>, percent: u8, clear_at: u8) -> String {
    let full = percent_full(percent, clear_at);
    let note = note_instruction(position, mission);
    format!(
        "{full} Before anything else, {note}, starting 'Handoff:': what's done, what's next, the files and decisions that matter, and anything you'd hate to lose. Then end your turn. Legion will start you again with a fresh conversation that reads that note."
    )
}

/// What a session is told when its conversation fills up in the middle of a turn.
pub fn wrap_up_request(position: &str, mission: Option<u32>, percent: u8, clear_at: u8) -> String {
    let full = percent_full(percent, clear_at);
    let note = note_instruction(position, mission);
    format!(
        "{full} Wrap up now: commit what builds and passes, then {note}, starting 'Handoff:': what's done, what's next, the files and decisions that matter. Then end your turn; if it's still running soon, Legion stops it. Legion will start you again with a fresh conversation that reads that note."
    )
}

/// How a handoff note starts; the note request asks for it.
const HANDOFF_NOTE_START: &str = "Handoff:";
/// A first prompt goes on the command line, so a runaway note is cut here.
const HANDOFF_NOTE_MAX_CHARS: usize = 20_000;

/// Why a commander is being started again, as its first prompt opens.
pub const COMMANDER_FULL_WHY: &str = "Legion started you with a fresh conversation because the last one was full.";

/// The commander's newest 'Handoff:' note in a deployment's log, oldest first.
pub fn newest_commander_handoff(entries: &[Entry]) -> Option<&Entry> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.from == COMMANDER && entry.kind == EntryKind::Note && entry.text.trim_start().starts_with(HANDOFF_NOTE_START))
}

/// What a commander started again is told first: why, and its newest
/// 'Handoff:' note, so it needn't read the whole deployment log to find it.
pub fn commander_restart_prompt(why: &str, handoff_note: Option<&Entry>) -> String {
    let narrow = "For anything newer, read only part of the log: the log tool takes kinds, since and limit.";
    match handoff_note {
        Some(note) => {
            let text = note.text.trim();
            let shown: String = text.chars().take(HANDOFF_NOTE_MAX_CHARS).collect();
            let cut = if shown.len() < text.len() { format!("\n\n(cut at {HANDOFF_NOTE_MAX_CHARS} characters; the rest is in log entry #{})", note.id) } else { String::new() };
            format!("{why} Your last handoff note (log entry #{}):\n\n{shown}{cut}\n\nCarry on from it. Check the missions with the missions tool. {narrow}", note.id)
        }
        None => format!("{why} Check the missions with the missions tool, and carry on from there. {narrow}"),
    }
}

/// The first prompt of a fresh operator session.
pub fn fresh_start_prompt(mission: Option<u32>) -> String {
    let source = match mission {
        Some(number) => format!("mission {number}'s log entries (the log tool, mission {number})"),
        None => "the deployment log (the log tool)".to_string(),
    };
    format!("Legion started you with a fresh conversation because the last one was full. Read your 'Handoff:' note in {source} and carry on from it.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_conversation_with_work_is_asked_for_a_note() {
        let (phase, action) = on_turn_end(HandoverPhase::Working, Some(31), Some(30), true);
        assert_eq!(phase, HandoverPhase::NoteAsked);
        assert_eq!(action, Some(HandoverAction::AskForNote { percent: 31, clear_at: 30 }));
    }

    #[test]
    fn the_turn_after_the_note_restarts_it() {
        assert_eq!(on_turn_end(HandoverPhase::NoteAsked, Some(33), Some(30), true), (HandoverPhase::Restarting, Some(HandoverAction::Restart)));
    }

    #[test]
    fn under_the_line_with_no_work_or_never_clearing_it_carries_on() {
        assert_eq!(on_turn_end(HandoverPhase::Working, Some(29), Some(30), true), (HandoverPhase::Working, None));
        assert_eq!(on_turn_end(HandoverPhase::Working, Some(60), Some(30), false), (HandoverPhase::Working, None));
        assert_eq!(on_turn_end(HandoverPhase::Working, Some(60), None, true), (HandoverPhase::Working, None));
        assert_eq!(on_turn_end(HandoverPhase::Working, None, Some(30), true), (HandoverPhase::Working, None));
    }

    #[test]
    fn a_restarting_session_does_nothing_more() {
        assert_eq!(on_turn_end(HandoverPhase::Restarting, Some(90), Some(30), true), (HandoverPhase::Restarting, None));
    }

    #[test]
    fn claude_summarizes_ten_points_past_clear_at_at_most_95() {
        assert_eq!(autocompact_percent(30), 40);
        assert_eq!(autocompact_percent(90), 95);
    }

    fn note(id: i64, from: &str, text: &str) -> Entry {
        Entry { id, deployment: "r".into(), at_ms: 0, mission: None, from: from.into(), to: None, kind: EntryKind::Note, text: text.into(), answers: None }
    }

    #[test]
    fn a_restarted_commander_is_handed_its_newest_handoff_note() {
        let log = [
            note(1, COMMANDER, "Handoff: old"),
            note(2, "builder", "Handoff: not the commander's"),
            note(3, COMMANDER, "  Handoff: mission 4 waits on review"),
            note(4, COMMANDER, "finished mission 3"),
        ];
        let newest = newest_commander_handoff(&log).unwrap();
        assert_eq!(newest.id, 3);
        let prompt = commander_restart_prompt(COMMANDER_FULL_WHY, Some(newest));
        assert!(prompt.starts_with(COMMANDER_FULL_WHY));
        assert!(prompt.contains("(log entry #3):\n\nHandoff: mission 4 waits on review\n\nCarry on from it."), "{prompt}");
        assert!(prompt.contains("kinds, since and limit") && !prompt.contains("deployment log (the log tool)"));
        assert!(newest_commander_handoff(&log[..0]).is_none());
        assert!(!commander_restart_prompt("Restarted.", None).contains("handoff note"));
    }

    #[test]
    fn a_runaway_handoff_note_is_cut() {
        let long = note(9, COMMANDER, &format!("Handoff: {}", "x".repeat(HANDOFF_NOTE_MAX_CHARS * 2)));
        let prompt = commander_restart_prompt("Restarted.", Some(&long));
        assert!(prompt.len() < HANDOFF_NOTE_MAX_CHARS + 1000 && prompt.contains("the rest is in log entry #9"));
    }

    #[test]
    fn operators_note_on_their_mission_and_the_commander_in_the_log() {
        assert!(note_request("builder", Some(8), 55, 30).contains("add a note to mission 8"));
        assert!(note_request(COMMANDER, None, 40, 30).contains("to the deployment log"));
        assert!(fresh_start_prompt(Some(8)).contains("mission 8's log entries"));
    }
}
