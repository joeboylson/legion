//! The action record is kept by the day it was written, in UTC, so no day
//! repeats or goes missing when the clocks change.

pub const MILLISECONDS_PER_DAY: i64 = 24 * 60 * 60 * 1000;

/// Days since 1970 of a time in milliseconds since 1970.
pub fn day_of(at_ms: i64) -> i64 {
    at_ms.div_euclid(MILLISECONDS_PER_DAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_runs_from_midnight_to_just_before_the_next() {
        assert_eq!(day_of(0), 0);
        assert_eq!(day_of(MILLISECONDS_PER_DAY - 1), 0);
        assert_eq!(day_of(MILLISECONDS_PER_DAY), 1);
        assert_eq!(day_of(-1), -1);
    }
}
