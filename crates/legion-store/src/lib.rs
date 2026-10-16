//! The store contract: everything legiond keeps, behind a trait each storage
//! adapter implements. legiond only talks to a `Store`; which adapter stands
//! behind it is chosen where legiond opens one.

mod clock;
mod entry_filter;
mod mission_standing;
mod records;
mod session_endings;
mod store;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use clock::now_ms;
pub use records::{MissionRecord, PartCheckout, RunningSession, Worktree};
pub use session_endings::{ended_text, LEGIOND_STOPPED_REASON, RESTARTED_FRESH_REASON};
pub use store::Store;
