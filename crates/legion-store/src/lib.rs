//! The store contract: everything legiond keeps, its action record
//! included, behind a trait each storage adapter implements. legiond only talks to a `Store`; which adapter stands
//! behind it is chosen where legiond opens one.

mod clock;
mod decision_columns;
mod entry_filter;
mod envelope_columns;
mod mission_standing;
mod record_days;
mod records;
mod session_endings;
mod store;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use clock::now_ms;
pub use decision_columns::{decision_columns, decision_record, DecisionColumns, StoredDecision};
pub use envelope_columns::{envelope_columns, recorded_envelope, EnvelopeColumns};
pub use record_days::{day_of, MILLISECONDS_PER_DAY};
pub use records::{DecisionRecord, MissionRecord, PartCheckout, ReaderPlace, RecordDay, RecordedEnvelope, RunningSession, Worktree, RECORD_START};
pub use session_endings::{ended_text, LEGIOND_STOPPED_REASON, RESTARTED_FRESH_REASON};
pub use store::Store;
