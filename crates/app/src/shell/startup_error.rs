use crate::runtime_data::{HostStartupError, HostStartupIssue};

pub(super) fn startup_error_copy(error: HostStartupError) -> String {
    let message = match error.issue {
        HostStartupIssue::HomeDirectoryUnavailable => "Home directory is unavailable",
        HostStartupIssue::DataDirectoryUnavailable => "App data directory is unavailable",
        HostStartupIssue::LoginShellUnknown => "Hull could not determine your login shell.",
        HostStartupIssue::LoginShellFailed => "Hull could not load your login shell environment.",
        HostStartupIssue::RuntimePreparation => "The agent service could not be prepared.",
        HostStartupIssue::DriverStart => "The agent service thread could not be started.",
        HostStartupIssue::DriverStopped => "The agent service stopped before it was ready.",
        HostStartupIssue::CoordinatorBusy => {
            "Hull is already open. Focus the existing window to continue."
        }
        HostStartupIssue::SqliteTooOld => {
            "This database needs a newer SQLite version. Update Hull, then try again."
        }
        HostStartupIssue::StoreOpen => {
            "Hull could not open its database. Keep the data folder unchanged, then restart Hull."
        }
        HostStartupIssue::McpConfig => "Project MCP configuration could not be loaded",
        HostStartupIssue::ProjectRoot => "Project directory could not be opened",
        HostStartupIssue::Runtime => "The agent service could not finish starting.",
        HostStartupIssue::Scheduler => "Hull routine scheduler could not start",
        HostStartupIssue::PendingMessages => "Hull could not deliver saved messages",
    };
    match error.backup {
        Some(backup) => {
            format!("{message}. Hull moved your old data to {backup} in the data folder.")
        }
        None => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_failure_copy_preserves_backup_location_and_recovery_hint() {
        let error = HostStartupError {
            issue: HostStartupIssue::SqliteTooOld,
            backup: Some("hull.sqlite.v77.bak".into()),
        };
        let message = startup_error_copy(error);
        assert!(message.contains("Update Hull"));
        assert!(message.contains("hull.sqlite.v77.bak"));
    }
}
