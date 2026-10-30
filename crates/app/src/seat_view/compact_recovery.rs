//! Local recovery commands do not depend on the currently selected provider.

pub(super) fn is_recovery_input(message: &str) -> bool {
    let message = message.trim_start();
    ["/compact-saved", "/compact-retry"].iter().any(|name| {
        name.starts_with(message)
            || message
                .strip_prefix(*name)
                .is_some_and(|arguments| arguments.starts_with(char::is_whitespace))
    })
}

pub(super) fn is_explicit_recovery(message: &str) -> bool {
    matches!(
        hull_runtime::commands::parse_compact_retry_command(message),
        Ok(Some(_))
    ) || matches!(
        hull_runtime::commands::parse_saved_compact_query(message),
        Ok(Some(_))
    )
}
