use crate::runtime_data::{HostStartupError, HostStartupIssue};

pub(super) fn startup_error_copy(error: HostStartupError) -> String {
    let message = match error.issue {
        HostStartupIssue::HomeDirectoryUnavailable => {
            "Hull couldn’t find your home folder. Check that it is available, then retry."
        }
        HostStartupIssue::DataDirectoryUnavailable => {
            "Hull couldn’t open its data folder. Check that it is available, then retry."
        }
        HostStartupIssue::LoginShellUnknown | HostStartupIssue::LoginShellFailed => {
            "Hull couldn’t prepare your environment. Check your account settings, then retry."
        }
        HostStartupIssue::RuntimePreparation
        | HostStartupIssue::DriverStart
        | HostStartupIssue::DriverStopped => {
            "Hull couldn’t finish starting. Quit and reopen Hull, then retry."
        }
        HostStartupIssue::CoordinatorBusy => {
            "Hull is already open. Focus the existing window to continue."
        }
        HostStartupIssue::SqliteTooOld => {
            "This database needs a newer SQLite version. Update Hull, then try again."
        }
        HostStartupIssue::StoreOpen => {
            "Hull couldn’t open its data. Keep the data folder unchanged, then restart Hull."
        }
        HostStartupIssue::McpConfig => {
            "Hull couldn’t load the project's tool settings. Check the settings, then retry."
        }
        HostStartupIssue::ProjectRoot => {
            "Hull couldn’t open the project folder. Check that it is available, then retry."
        }
        HostStartupIssue::Runtime | HostStartupIssue::Scheduler => {
            "Hull couldn’t finish starting. Quit and reopen Hull, then retry."
        }
        HostStartupIssue::PendingMessages => {
            "Hull couldn’t deliver saved messages. Quit and reopen Hull, then retry."
        }
    };
    match error.backup {
        Some(backup) => {
            format!("{message} Previous data was saved as {backup} in the data folder.")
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
            "Hull couldn’t open its data. Keep the data folder unchanged, then restart Hull."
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
