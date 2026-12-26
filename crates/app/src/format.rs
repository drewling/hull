//! Shared text formatting for values shown on more than one screen.

use hull_core::Timestamp;
use jiff::tz::TimeZone;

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

/// When something happened, for a row: `Just now`, `2h ago`, `Yesterday`, then `12 Dec`.
pub(crate) fn age_label(at: Timestamp) -> String {
    age_label_at(at, Timestamp::now(), &TimeZone::system())
}

/// `12 Dec`, with the year when it is not this one.
pub(crate) fn short_date(at: Timestamp) -> String {
    short_date_at(at, Timestamp::now(), &TimeZone::system())
}

fn age_label_at(at: Timestamp, now: Timestamp, timezone: &TimeZone) -> String {
    let day = at.as_utc().to_zoned_datetime(timezone.clone()).date();
    let today = now.as_utc().to_zoned_datetime(timezone.clone()).date();
    if day >= today {
        let age = relative_age(
            now.as_utc()
                .as_second()
                .saturating_sub(at.as_utc().as_second()),
        );
        return if age == "now" {
            "Just now".to_owned()
        } else {
            format!("{age} ago")
        };
    }
    if today.yesterday().is_ok_and(|yesterday| day == yesterday) {
        return "Yesterday".to_owned();
    }
    short_date_at(at, now, timezone)
}

/// The day a date break names: `Today`, `Yesterday`, else its short date.
pub(crate) fn day_label(at: Timestamp, now: Timestamp, timezone: &TimeZone) -> String {
    let day = at.as_utc().to_zoned_datetime(timezone.clone()).date();
    let today = now.as_utc().to_zoned_datetime(timezone.clone()).date();
    if day >= today {
        "Today".to_owned()
    } else if today.yesterday().is_ok_and(|yesterday| day == yesterday) {
        "Yesterday".to_owned()
    } else {
        short_date_at(at, now, timezone)
    }
}

fn short_date_at(at: Timestamp, now: Timestamp, timezone: &TimeZone) -> String {
    let local = at.as_utc().to_zoned_datetime(timezone.clone());
    let format = if local.year() == now.as_utc().to_zoned_datetime(timezone.clone()).year() {
        "%-d %b"
    } else {
        "%-d %b %Y"
    };
    local.strftime(format).to_string()
}

/// Control and bidirectional formatting characters, which display labels never keep.
pub(crate) fn is_control_or_bidi(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// Agent-supplied text a person reads, without control and bidirectional formatting characters.
pub(crate) fn without_control_and_bidi(text: &str) -> String {
    text.chars().filter(|&c| !is_control_or_bidi(c)).collect()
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
        Timestamp::now()
            .as_utc()
            .as_second()
            .saturating_sub(at.as_utc().as_second()),
    )
}

/// Local month, day and time for a last-updated label: `Oct 26, 3:04 PM`.
pub(crate) fn local_month_day_time(at: hull_core::Timestamp) -> String {
    at.as_utc()
        .to_zoned_datetime(TimeZone::system())
        .strftime("%b %-d, %-I:%M %p")
        .to_string()
}

/// A message's local time against an injected clock and timezone: `9:41 AM` today, otherwise
/// the date too, as in `Dec 3, 9:41 AM`.
pub(crate) fn message_time(at: Timestamp, now: Timestamp, timezone: &TimeZone) -> String {
    let local = at.as_utc().to_zoned_datetime(timezone.clone());
    if local.date() == now.as_utc().to_zoned_datetime(timezone.clone()).date() {
        local.strftime("%-I:%M %p").to_string()
    } else {
        local.strftime("%b %-d, %-I:%M %p").to_string()
    }
}

/// Format a timestamp relative to an injected clock and timezone.
///
/// Today uses a time; older dates use a month and day. The compact label omits
/// the timezone abbreviation (first value) while the full label (second) keeps it for an unambiguous tooltip.
pub(crate) fn format_local_timestamp(
    timestamp: Timestamp,
    now: Timestamp,
    timezone: &TimeZone,
) -> (String, String) {
    let local = timestamp.as_utc().to_zoned_datetime(timezone.clone());
    let local_now = now.as_utc().to_zoned_datetime(timezone.clone());
    let compact = if local.date() == local_now.date() {
        local.strftime("%-I:%M %p").to_string()
    } else {
        local.strftime("%b %-d").to_string()
    };

    (
        compact,
        local.strftime("%B %-d, %Y at %-I:%M:%S %p %Z").to_string(),
    )
}

/// `$0.12`, or `At least $0.12` when some responses had no catalog price. `None` below a cent or
/// with no price at all, so an unknown cost never reads as zero.
pub(crate) fn cost_label(micros: u64, responses: u64, priced_responses: u64) -> Option<String> {
    let cents = micros / 10_000;
    if cents == 0 || priced_responses == 0 {
        return None;
    }
    let amount = format!("${}.{:02}", cents / 100, cents % 100);
    Some(if priced_responses < responses {
        format!("At least {amount}")
    } else {
        amount
    })
}

/// `1024` reads `1,024`.
pub(crate) fn grouped_count(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::{age_label_at, cost_label, grouped_count, message_time, without_control_and_bidi};
    use hull_core::Timestamp;
    use jiff::tz::TimeZone;

    #[test]
    fn display_labels_lose_control_and_bidi_marks_but_keep_rtl_text_and_emoji() {
        assert_eq!(
            without_control_and_bidi("a\u{202e}b\u{2066}c\u{200f}\nd\u{7}"),
            "abcd"
        );
        assert_eq!(without_control_and_bidi("שלום 👩‍💻"), "שלום 👩‍💻");
        assert_eq!(without_control_and_bidi("\u{200e}"), "");
    }

    #[test]
    fn activity_details_distinguish_the_repeated_hour_after_local_midnight() {
        let at = |text: &str| Timestamp::from_utc(text.parse().unwrap()).unwrap();
        let zone = TimeZone::get("America/New_York").unwrap();
        let now = at("2026-11-01T06:30:00Z");
        let labels = |time| super::format_local_timestamp(time, now, &zone);
        assert_eq!(labels(at("2026-11-01T03:59:00Z")).0, "Oct 31");
        assert_eq!(
            labels(at("2026-11-01T05:30:00Z")).1,
            "November 1, 2026 at 1:30:00 AM EDT"
        );
        assert_eq!(labels(now).1, "November 1, 2026 at 1:30:00 AM EST");
    }

    #[test]
    fn message_time_adds_the_date_only_for_earlier_days() {
        let at = |text: &str| Timestamp::from_utc(text.parse().unwrap()).unwrap();
        let now = at("2026-12-10T18:00:00Z");
        let utc = TimeZone::UTC;
        assert_eq!(
            message_time(at("2026-12-10T09:41:00Z"), now, &utc),
            "9:41 AM"
        );
        assert_eq!(
            message_time(at("2026-12-03T21:05:00Z"), now, &utc),
            "Dec 3, 9:05 PM"
        );
        // The day is the viewer's, not UTC's.
        let tokyo = TimeZone::get("Asia/Tokyo").unwrap();
        assert_eq!(
            message_time(at("2026-12-10T16:00:00Z"), now, &tokyo),
            "1:00 AM"
        );
        assert_eq!(
            message_time(at("2026-12-09T14:30:00Z"), now, &tokyo),
            "Dec 9, 11:30 PM"
        );
    }

    #[test]
    fn ages_read_as_hours_then_yesterday_then_a_date() {
        let at = |text: &str| Timestamp::from_utc(text.parse().unwrap()).unwrap();
        let now = at("2026-12-22T18:00:00Z");
        let age = |text: &str| age_label_at(at(text), now, &TimeZone::UTC);
        assert_eq!(age("2026-12-22T18:00:00Z"), "Just now");
        assert_eq!(age("2026-12-22T16:00:00Z"), "2h ago");
        assert_eq!(age("2026-12-21T23:00:00Z"), "Yesterday");
        assert_eq!(age("2026-12-12T09:00:00Z"), "12 Dec");
        assert_eq!(age("2025-12-12T09:00:00Z"), "12 Dec 2025");
    }

    #[test]
    fn cost_label_never_reads_an_unknown_price_as_zero() {
        assert_eq!(cost_label(0, 0, 0), None);
        assert_eq!(cost_label(0, 2, 0), None);
        assert_eq!(cost_label(0, 2, 2), None);
        assert_eq!(cost_label(9_999, 2, 2), None);
        assert_eq!(cost_label(12_300, 2, 1).as_deref(), Some("At least $0.01"));
        assert_eq!(cost_label(1_500_000, 2, 2).as_deref(), Some("$1.50"));
    }

    #[test]
    fn grouped_count_separates_thousands() {
        assert_eq!(grouped_count(10_000), "10,000");
        assert_eq!(grouped_count(200_000), "200,000");
    }
}
