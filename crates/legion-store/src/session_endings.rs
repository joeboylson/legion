//! What a session-ended entry says. legiond writes it and a store reads it
//! back, to tell an end that carries work over to the next session from one
//! that leaves it behind.

/// A handover restart: the position's work goes on in a fresh conversation.
pub const RESTARTED_FRESH_REASON: &str = "restarted with a fresh conversation";
/// Legiond stopping cuts every session off; they come back when it starts.
pub const LEGIOND_STOPPED_REASON: &str = "legiond was stopped";

/// A session Legion stopped says why, never an exit status: the kill made it up.
pub fn ended_text(position: &str, stopped_because: Option<&str>, how_it_ended: &str) -> String {
    match stopped_because {
        Some(reason) => format!("{position}'s session stopped ({reason})"),
        None => format!("{position}'s session ended ({how_it_ended})"),
    }
}
