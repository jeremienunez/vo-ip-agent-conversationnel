//! Dates, as they are written for others.

use prost_types::Timestamp;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// `2026-12-23T10:15:00Z`
pub fn rfc3339(date: OffsetDateTime) -> String {
    // Only fails for the years after 9999.
    date.format(&Rfc3339).unwrap_or_default()
}

pub fn to_timestamp(date: OffsetDateTime) -> Timestamp {
    Timestamp {
        seconds: date.unix_timestamp(),
        nanos: i32::try_from(date.nanosecond()).unwrap_or_default(),
    }
}

/// `None` for what is not a date.
pub fn from_timestamp(timestamp: Timestamp) -> Option<OffsetDateTime> {
    let date = OffsetDateTime::from_unix_timestamp(timestamp.seconds).ok()?;
    date.replace_nanosecond(u32::try_from(timestamp.nanos).ok()?)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_survive_the_journey() {
        let timestamp = Timestamp {
            seconds: 1_798_020_900,
            nanos: 500_000_000,
        };
        let date = from_timestamp(timestamp).unwrap();
        assert_eq!(rfc3339(date), "2026-12-23T10:15:00.5Z");
        assert_eq!(to_timestamp(date), timestamp);
        let nonsense = Timestamp {
            seconds: i64::MAX,
            nanos: -1,
        };
        assert_eq!(from_timestamp(nonsense), None);
    }
}
