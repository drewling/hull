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
    fn second_hull_start_shows_focus_existing_window_hint() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("data");
        std::fs::create_dir(&root).unwrap();
        let _first = crate::runtime_data::test_support::start_test_host(root.clone()).unwrap();
        let Err(error) = crate::runtime_data::test_support::start_test_host(root.clone()) else {
            panic!("second startup must fail while the coordinator is owned");
        };
        let message = startup_error_copy(error);
        assert_eq!(
            message,
            "Hull is already open. Focus the existing window to continue."
        );
        assert!(!message.contains(&root.to_string_lossy().into_owned()));
    }

    #[test]
    fn database_open_failure_shows_safe_recovery_hint_without_private_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("private-data-path");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("hull.sqlite")).unwrap();
        let Err(error) = crate::runtime_data::test_support::start_test_host(root.clone()) else {
            panic!("startup must fail when the database path is a directory");
        };
        let message = startup_error_copy(error);
        assert_eq!(
            message,
            "Hull could not open its database. Keep the data folder unchanged, then restart Hull."
        );
        assert!(!message.contains("private-data-path"));
        assert!(!message.contains(&root.to_string_lossy().into_owned()));
    }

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
