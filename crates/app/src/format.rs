//! Shared text formatting for values shown on more than one screen.

use chrono::TimeZone;
use hull_core::Timestamp;

/// Compact age for a list column: `now`, `5m`, `3h`, `2d`, `4mo`, `1y`.
///
/// Negative input (a clock running behind the observed event) reads as `now`
/// instead of a negative age. Every label fits in four characters so roster
/// and project home columns keep their width.
pub(crate) fn relative_age(elapsed_seconds: i64) -> String {
    let minutes = elapsed_seconds.max(0) / 60;
    if minutes == 0 {
        return "now".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d");
    }
    let months = days / 30;
    if months < 12 {
        return format!("{months}mo");
    }
    format!("{}y", months / 12)
}

/// `text` cut to at most `max_chars` characters, ending in `…` when cut.
pub(crate) fn ellipsize(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let kept = text
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    format!("{kept}…")
}

/// Relative age recalculated when the owning view renders.
pub(crate) fn relative_age_since(at: hull_core::Timestamp) -> String {
    relative_age(
        chrono::Utc::now()
            .timestamp()
            .saturating_sub(at.as_utc().timestamp()),
    )
}

/// Local month, day and time for a last-updated label: `Oct 26, 3:04 PM`.
pub(crate) fn local_month_day_time(at: hull_core::Timestamp) -> String {
    at.as_utc()
        .with_timezone(&chrono::Local)
        .format("%b %-d, %-I:%M %p")
        .to_string()
}

/// A compact local timestamp for lists and a complete local value for tooltips.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalTimestampDisplay {
    pub compact: String,
    pub full: String,
}

/// Format a timestamp relative to an injected clock and timezone.
///
/// Today uses a time; older dates use a month and day. The compact label omits
/// the timezone abbreviation while the full label keeps it for an unambiguous tooltip.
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
        local.format("%-I:%M %p").to_string()
    } else {
        local.format("%b %-d").to_string()
    };

    LocalTimestampDisplay {
        compact,
        full: local.format("%B %-d, %Y at %-I:%M:%S %p %Z").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{ellipsize, format_local_timestamp, relative_age};
    use chrono::{DateTime, FixedOffset};
    use hull_core::Timestamp;

    #[test]
    fn ellipsize_keeps_short_text_and_caps_long_text_at_the_limit() {
        assert_eq!(ellipsize("Hull", 28), "Hull");
        let cut = ellipsize("abcdefghijklmnopqrstuvwxyz123456789", 32);
        assert_eq!(cut.chars().count(), 32);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn relative_age_is_compact_at_unit_boundaries() {
        let cases = [
            (-1, "now"),
            (0, "now"),
            (59, "now"),
            (60, "1m"),
            (3_599, "59m"),
            (3_600, "1h"),
            (86_399, "23h"),
            (86_400, "1d"),
            (2_592_000, "1mo"),
            (31_536_000, "1y"),
        ];

        for (seconds, expected) in cases {
            let age = relative_age(seconds);
            assert_eq!(age, expected, "elapsed seconds: {seconds}");
            assert!(
                age.chars().count() <= 4,
                "age should fit a list column: {age}"
            );
        }
    }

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
        assert_eq!(today.compact, "1:15 AM");
        assert_eq!(today.full, "October 25, 2026 at 1:15:00 AM +02:00");

        let older = format_local_timestamp(timestamp("2026-10-23T23:15:00Z"), now, &timezone);
        assert_eq!(older.compact, "Oct 24");
    }
}
