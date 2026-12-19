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
        HostStartupIssue::NewerData => {
            "This data was saved by a newer version of Hull. Update Hull to open it."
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
    fn newer_database_reports_update_without_changing_data() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().to_owned();
        let mut host = crate::runtime_data::test_support::start_test_host(root.clone()).unwrap();
        crate::runtime_data::test_support::shutdown_test_host(&mut host);
        drop(host);
        let database = rusqlite::Connection::open(root.join("hull.sqlite")).unwrap();
        let current: i64 = database
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        database
            .pragma_update(None, "user_version", current + 1)
            .unwrap();
        drop(database);
        let error = crate::runtime_data::test_support::start_test_host(root.clone())
            .err()
            .unwrap();
        assert_eq!(error.issue, HostStartupIssue::NewerData);
        assert_eq!(
            startup_error_copy(error),
            "This data was saved by a newer version of Hull. Update Hull to open it."
        );
        let database = rusqlite::Connection::open(root.join("hull.sqlite")).unwrap();
        let version: i64 = database
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, current + 1);
    }
}
