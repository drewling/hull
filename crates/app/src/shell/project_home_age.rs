use crate::format::relative_age;

pub(super) fn active_time_label(seconds: i64) -> String {
    format!("Active {}", relative_age(seconds))
}

pub(super) fn waiting_time_label(seconds: i64) -> String {
    format!("Waiting {}", relative_age(seconds))
}
