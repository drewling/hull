use chrono::TimeZone;

use crate::Timestamp;

/// A compact local timestamp for lists and a complete local value for tooltips.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalTimestampDisplay {
    pub compact: String,
    pub full: String,
}

/// Format a timestamp relative to an injected clock and timezone.
///
/// Today uses a time; older dates use a month and day. Both labels include the
/// timezone abbreviation so the local wall time remains unambiguous.
#[must_use]
pub fn format_local_timestamp<Tz: TimeZone>(
    timestamp: Timestamp,
    now: Timestamp,
    timezone: &Tz,
) -> LocalTimestampDisplay
where
    Tz::Offset: std::fmt::Display,
{
    let local = timestamp.as_utc().with_timezone(timezone);
    let local_now = now.as_utc().with_timezone(timezone);
    let compact = if local.date_naive() == local_now.date_naive() {
        local.format("%-I:%M %p %Z").to_string()
    } else {
        local.format("%b %-d %Z").to_string()
    };

    LocalTimestampDisplay {
        compact,
        full: local.format("%B %-d, %Y at %-I:%M:%S %p %Z").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, FixedOffset};

    use super::format_local_timestamp;
    use crate::Timestamp;

    fn timestamp(value: &str) -> Timestamp {
        Timestamp::from_utc(
            DateTime::parse_from_rfc3339(value)
                .expect("test timestamp parses")
                .to_utc(),
        )
    }

    #[test]
    fn local_timestamp_uses_clock_day_and_timezone_for_compact_and_full_labels() {
        let timezone = FixedOffset::east_opt(2 * 60 * 60).expect("valid offset");
        let now = timestamp("2026-10-25T00:30:00Z");

        let today = format_local_timestamp(timestamp("2026-10-24T23:15:00Z"), now, &timezone);
        assert_eq!(today.compact, "1:15 AM +02:00");
        assert_eq!(today.full, "October 25, 2026 at 1:15:00 AM +02:00");

        let older = format_local_timestamp(timestamp("2026-10-23T23:15:00Z"), now, &timezone);
        assert_eq!(older.compact, "Oct 24 +02:00");
    }
}
