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

pub(crate) fn truncate_seat_name(name: &str, max_chars: usize) -> String {
    let chars = name.chars().collect::<Vec<_>>();
    if chars.len() <= max_chars || max_chars < 2 {
        return name.to_owned();
    }

    let visible_chars = max_chars - 1;
    if seat_name_has_id_suffix(name) {
        let prefix_chars = visible_chars.div_ceil(2);
        let suffix_chars = visible_chars - prefix_chars;
        let prefix = chars[..prefix_chars].iter().collect::<String>();
        let suffix = chars[chars.len() - suffix_chars..]
            .iter()
            .collect::<String>();
        format!("{prefix}…{suffix}")
    } else {
        let prefix = chars[..visible_chars].iter().collect::<String>();
        format!("{prefix}…")
    }
}

pub(crate) fn seat_name_has_id_suffix(name: &str) -> bool {
    let suffix = name.rsplit(['-', '_']).next().unwrap_or(name);
    !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_digit())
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

/// Format a timestamp relative to an injected clock and timezone.
///
/// Today uses a time; older dates use a month and day. The compact label omits
/// the timezone abbreviation (first value) while the full label (second) keeps it for an unambiguous tooltip.
pub(crate) fn format_local_timestamp<Tz: TimeZone>(
    timestamp: Timestamp,
    now: Timestamp,
    timezone: &Tz,
) -> (String, String)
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

    (
        compact,
        local.format("%B %-d, %Y at %-I:%M:%S %p %Z").to_string(),
    )
}

/// Dollars with at least cents and no trailing zeros below them: `$1.50`, `$0.0123`.
pub(crate) fn usd(micros: u64) -> String {
    let mut fraction = format!("{:06}", micros % 1_000_000);
    while fraction.ends_with('0') && fraction.len() > 2 {
        fraction.pop();
    }
    format!("${}.{fraction}", micros / 1_000_000)
}

/// `Cost $X`, `At least $X` when some responses had no catalog price, or `Tokens only` when
/// none did. `None` before any response is recorded, so an unknown cost never reads as zero.
pub(crate) fn cost_label(micros: u64, responses: u64, priced_responses: u64) -> Option<String> {
    Some(match (responses, priced_responses) {
        (0, _) => return None,
        (_, 0) => "Tokens only".to_owned(),
        (all, priced) if priced < all => format!("At least {}", usd(micros)),
        _ => format!("Cost {}", usd(micros)),
    })
}

/// Cost plus cache hit rate for one seat or mission.
pub(crate) fn usage_label(usage: &hull_core::UsageTotals) -> Option<String> {
    let cost = cost_label(usage.cost_microusd, usage.responses, usage.priced_responses)?;
    Some(match usage.cache_hit_percent() {
        Some(percent) => format!("{cost} · {percent}% cached"),
        None => cost,
    })
}

#[cfg(test)]
mod tests {
    use super::{cost_label, ellipsize, format_local_timestamp, relative_age};
    use chrono::{DateTime, FixedOffset};
    use hull_core::Timestamp;

    #[test]
    fn cost_label_never_reads_an_unknown_price_as_zero() {
        assert_eq!(cost_label(0, 0, 0), None);
        assert_eq!(cost_label(0, 2, 0).as_deref(), Some("Tokens only"));
        assert_eq!(
            cost_label(12_300, 2, 1).as_deref(),
            Some("At least $0.0123")
        );
        assert_eq!(cost_label(1_500_000, 2, 2).as_deref(), Some("Cost $1.50"));
    }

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

        let (today_compact, today_full) =
            format_local_timestamp(timestamp("2026-10-24T23:15:00Z"), now, &timezone);
        assert_eq!(today_compact, "1:15 AM");
        assert_eq!(today_full, "October 25, 2026 at 1:15:00 AM +02:00");

        let (older_compact, _) =
            format_local_timestamp(timestamp("2026-10-23T23:15:00Z"), now, &timezone);
        assert_eq!(older_compact, "Oct 24");
    }
}
