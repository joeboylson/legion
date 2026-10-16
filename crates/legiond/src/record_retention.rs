//! How long each store keeps its action record: 14 days, never forgetting
//! what a reader hasn't read yet, but capped in size, so a reader that stops
//! can't fill the disk. Past the cap the oldest days go anyway, and a reader
//! that hadn't read them has fallen behind. Today's envelopes always stay.

use legion_store::{ReaderPlace, RecordDay, MILLISECONDS_PER_DAY};

pub const RECORD_KEEP_DAYS: i64 = 14;
/// Per store: a deployment's record, or the machine's own.
pub const RECORD_SIZE_CAP_BYTES: i64 = 500 * 1024 * 1024;
/// How often the record is kept to these limits.
pub const RECORD_KEEPING_GAP_MS: i64 = MILLISECONDS_PER_DAY;

/// What goes from one store's record.
#[derive(Debug, PartialEq, Eq)]
pub struct RecordRetention {
    /// Every envelope up to and including this place is forgotten.
    pub forget_through: Option<i64>,
    /// Readers whose unread envelopes go, moved to the oldest one left.
    pub fallen_behind: Vec<ReaderPlace>,
}

pub fn is_record_keeping_due(last_kept_ms: Option<i64>, now_ms: i64) -> bool {
    last_kept_ms.is_none_or(|kept_ms| now_ms - kept_ms >= RECORD_KEEPING_GAP_MS)
}

/// `days` oldest first, as a store counts them; `today` in days since 1970.
pub fn record_retention(days: &[RecordDay], places: &[ReaderPlace], today: i64, size_cap_bytes: i64) -> RecordRetention {
    let before_today: Vec<&RecordDay> = days.iter().filter(|day| day.day < today).collect();
    let slowest_place = places.iter().map(|place| place.sequence).min();
    let is_read_by_everyone = |day: &RecordDay| slowest_place.is_none_or(|place| place >= day.last_sequence);
    let is_expired = |day: &RecordDay| today - day.day > RECORD_KEEP_DAYS;
    let expired_through = before_today.iter().take_while(|day| is_expired(day) && is_read_by_everyone(day)).last().map(|day| day.last_sequence);

    let total_bytes: i64 = days.iter().map(|day| day.byte_count).sum();
    let bytes_before_forgetting_each = before_today.iter().scan(total_bytes, |bytes_left, day| {
        let bytes_before = *bytes_left;
        *bytes_left -= day.byte_count;
        Some((day.last_sequence, bytes_before))
    });
    let over_cap_through = bytes_before_forgetting_each.take_while(|(_, bytes_before)| *bytes_before > size_cap_bytes).last().map(|(last_sequence, _)| last_sequence);

    let forget_through = expired_through.max(over_cap_through);
    let fallen_behind = match forget_through {
        Some(through) => places
            .iter()
            .filter(|place| place.sequence < through)
            .map(|place| ReaderPlace { sequence: through, has_fallen_behind: true, ..place.clone() })
            .collect(),
        None => Vec::new(),
    };
    RecordRetention { forget_through, fallen_behind }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: i64 = 20_000;
    const SMALL_CAP: i64 = 100;

    /// A day `days_ago` whose last envelope is at `last_sequence`.
    fn day(days_ago: i64, last_sequence: i64, byte_count: i64) -> RecordDay {
        RecordDay { day: TODAY - days_ago, last_sequence, byte_count }
    }

    fn reader_at(sequence: i64) -> ReaderPlace {
        ReaderPlace { reader: "tcp".into(), sequence, has_fallen_behind: false }
    }

    fn nothing_goes() -> RecordRetention {
        RecordRetention { forget_through: None, fallen_behind: Vec::new() }
    }

    #[test]
    fn a_day_older_than_fourteen_days_goes_when_no_reader_needs_it() {
        let days = [day(16, 10, 1), day(15, 20, 1), day(14, 30, 1), day(0, 40, 1)];
        assert_eq!(record_retention(&days, &[], TODAY, SMALL_CAP), RecordRetention { forget_through: Some(20), fallen_behind: Vec::new() });
        assert_eq!(record_retention(&days, &[reader_at(25)], TODAY, SMALL_CAP).forget_through, Some(20), "read past it");
    }

    #[test]
    fn an_old_day_stays_while_a_reader_still_needs_it() {
        let days = [day(16, 10, 1), day(15, 20, 1), day(0, 40, 1)];
        assert_eq!(record_retention(&days, &[reader_at(5)], TODAY, SMALL_CAP), nothing_goes());
        let passed_first = record_retention(&days, &[reader_at(15), ReaderPlace { reader: "supabase".into(), ..reader_at(40) }], TODAY, SMALL_CAP);
        assert_eq!(passed_first.forget_through, Some(10), "only as far as the slowest reader");
        assert!(passed_first.fallen_behind.is_empty());
    }

    #[test]
    fn a_recent_day_stays_under_the_cap() {
        assert_eq!(record_retention(&[day(14, 10, 1), day(3, 20, 1), day(0, 30, 1)], &[], TODAY, SMALL_CAP), nothing_goes());
    }

    #[test]
    fn over_the_cap_the_oldest_days_go_and_a_reader_behind_falls_behind() {
        let days = [day(3, 10, 60), day(2, 20, 60), day(1, 30, 30), day(0, 40, 10)];
        let retention = record_retention(&days, &[reader_at(5), ReaderPlace { reader: "supabase".into(), ..reader_at(35) }], TODAY, SMALL_CAP);
        assert_eq!(retention.forget_through, Some(10), "160 bytes, then 100, which fits");
        assert_eq!(retention.fallen_behind, [ReaderPlace { sequence: 10, has_fallen_behind: true, ..reader_at(5) }]);
        let two_over = [day(3, 10, 60), day(2, 20, 60), day(1, 30, 60), day(0, 40, 10)];
        assert_eq!(record_retention(&two_over, &[], TODAY, SMALL_CAP).forget_through, Some(20), "190, then 130, then 70");
    }

    #[test]
    fn todays_envelopes_stay_even_over_the_cap_alone() {
        assert_eq!(record_retention(&[day(0, 40, SMALL_CAP * 10)], &[], TODAY, SMALL_CAP), nothing_goes());
        let retention = record_retention(&[day(20, 10, 1), day(0, 40, SMALL_CAP * 10)], &[], TODAY, SMALL_CAP);
        assert_eq!(retention.forget_through, Some(10), "everything before today goes, and no more");
    }

    #[test]
    fn an_empty_record_has_nothing_to_forget() {
        assert_eq!(record_retention(&[], &[reader_at(3)], TODAY, SMALL_CAP), nothing_goes());
    }

    #[test]
    fn the_record_is_kept_once_a_day() {
        let start_ms = TODAY * MILLISECONDS_PER_DAY;
        assert!(is_record_keeping_due(None, start_ms), "first thing after legiond starts");
        assert!(!is_record_keeping_due(Some(start_ms), start_ms + RECORD_KEEPING_GAP_MS - 1));
        assert!(is_record_keeping_due(Some(start_ms), start_ms + RECORD_KEEPING_GAP_MS));
    }
}
