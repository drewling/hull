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
    

    
    




}
