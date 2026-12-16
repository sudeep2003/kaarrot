use time::OffsetDateTime;

use crate::issue::error::{TlsError, ValidityErrorReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Validity {
    not_before: OffsetDateTime,
    not_after: OffsetDateTime,
}

impl Validity {
    pub fn new(not_before: OffsetDateTime, not_after: OffsetDateTime) -> Result<Self, TlsError> {
        if not_before > not_after {
            return Err(TlsError::Validity {
                reason: ValidityErrorReason::NotBeforeAfterNotAfter,
            });
        }
        if not_before.year() > 9998 || not_after.year() > 9998 {
            return Err(TlsError::Validity {
                reason: ValidityErrorReason::YearAbove9998,
            });
        }
        Ok(Self {
            not_before,
            not_after,
        })
    }

    #[must_use]
    pub fn not_before(&self) -> OffsetDateTime {
        self.not_before
    }

    #[must_use]
    pub fn not_after(&self) -> OffsetDateTime {
        self.not_after
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use time::{Date, Month, Time};

    use super::*;
    use crate::issue::error::ValidityErrorReason;

    fn at(year: i32, month: Month, day: u8) -> OffsetDateTime {
        Date::from_calendar_date(year, month, day)
            .unwrap()
            .with_time(Time::from_hms(0, 0, 0).unwrap())
            .assume_utc()
    }

    #[test]
    fn new_accepts_normal_range() {
        let v = Validity::new(at(2026, Month::January, 1), at(2027, Month::January, 1)).unwrap();
        assert_eq!(v.not_before(), at(2026, Month::January, 1));
        assert_eq!(v.not_after(), at(2027, Month::January, 1));
    }

    #[test]
    fn new_accepts_equal_endpoints() {
        let t = at(2026, Month::January, 1);
        let v = Validity::new(t, t).unwrap();
        assert_eq!(v.not_before(), t);
        assert_eq!(v.not_after(), t);
    }

    #[test]
    fn new_rejects_reversed() {
        let err =
            Validity::new(at(2027, Month::January, 1), at(2026, Month::January, 1)).unwrap_err();
        match err {
            TlsError::Validity { reason } => {
                assert_eq!(reason, ValidityErrorReason::NotBeforeAfterNotAfter);
            }
            other => panic!("expected Validity error, got {other:?}"),
        }
    }

    #[test]
    fn new_rejects_year_above_9998_via_9999_input() {
        let err =
            Validity::new(at(2026, Month::January, 1), at(9999, Month::January, 1)).unwrap_err();
        match err {
            TlsError::Validity { reason } => {
                assert_eq!(reason, ValidityErrorReason::YearAbove9998);
            }
            other => panic!("expected Validity error, got {other:?}"),
        }
    }

    #[test]
    fn new_accepts_2049_to_2050_cutover() {
        Validity::new(at(2049, Month::January, 1), at(2050, Month::January, 1)).unwrap();
    }

    #[test]
    fn new_accepts_pre_1950() {
        Validity::new(at(1900, Month::January, 1), at(2050, Month::January, 1)).unwrap();
    }

    #[test]
    fn accessors_return_inputs() {
        let nb = at(2024, Month::June, 15);
        let na = at(2025, Month::June, 15);
        let v = Validity::new(nb, na).unwrap();
        assert_eq!(v.not_before(), nb);
        assert_eq!(v.not_after(), na);
    }
}
