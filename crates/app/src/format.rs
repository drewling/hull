//! Shared text formatting for values shown on more than one screen.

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

/// Relative age recalculated when the owning view renders.
pub(crate) fn relative_age_since(at: hull_core::Timestamp) -> String {
    relative_age(
        chrono::Utc::now()
            .timestamp()
            .saturating_sub(at.as_utc().timestamp()),
    )
}

/// Local month and day for a dated list entry: `Oct 26`.
pub(crate) fn local_month_day(at: hull_core::Timestamp) -> String {
    at.as_utc()
        .with_timezone(&chrono::Local)
        .format("%b %-d")
        .to_string()
}

/// Local month, day and time for a last-updated label: `Oct 26, 3:04 PM`.
pub(crate) fn local_month_day_time(at: hull_core::Timestamp) -> String {
    at.as_utc()
        .with_timezone(&chrono::Local)
        .format("%b %-d, %-I:%M %p")
        .to_string()
}

#[cfg(test)]
mod tests {
    


}
