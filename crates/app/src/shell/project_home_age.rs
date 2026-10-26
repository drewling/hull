pub(super) fn active_time_label(seconds: i64) -> String {
    format!("Active {}", relative_age_label(seconds))
}

pub(super) fn waiting_time_label(seconds: i64) -> String {
    format!("Waiting {}", relative_age_label(seconds))
}

fn relative_age_label(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        "now".to_owned()
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3_600)
    } else {
        format!("{}d", seconds / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::{active_time_label, relative_age_label, waiting_time_label};

    #[test]
    fn project_home_uses_compact_age_units_for_active_and_waiting_states() {
        assert_eq!(relative_age_label(0), "now");
        assert_eq!(relative_age_label(59), "now");
        assert_eq!(relative_age_label(60), "1m");
        assert_eq!(relative_age_label(3_599), "59m");
        assert_eq!(relative_age_label(3_600), "1h");
        assert_eq!(relative_age_label(10_800), "3h");
        assert_eq!(relative_age_label(86_399), "23h");
        assert_eq!(relative_age_label(86_400), "1d");
        assert_eq!(relative_age_label(-1), "now");
        assert_eq!(active_time_label(7_200), "Active 2h");
        assert_eq!(waiting_time_label(300), "Waiting 5m");
        assert_eq!(waiting_time_label(10_800), "Waiting 3h");
    }
}
