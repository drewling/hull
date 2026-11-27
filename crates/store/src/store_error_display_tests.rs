use super::StoreError;
use std::error::Error as _;

#[test]
fn invalid_cursor_display_is_neutral_across_read_operations() {
    assert_eq!(
        StoreError::Read(crate::ReadErrorKind::InvalidCursor).to_string(),
        "cursor is invalid for the requested read"
    );
}

#[test]
fn storage_errors_hide_sql_json_and_filesystem_details_but_keep_sources() {
    let sqlite = StoreError::Persistence(crate::PersistenceError::Sqlite(
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
            Some("SELECT private_value FROM private_table".to_owned()),
        ),
    ));
    let json_input = "{\"private_value\": }";
    let serialization = StoreError::Persistence(crate::PersistenceError::Serialization(
        serde_json::from_str::<serde_json::Value>(json_input).expect_err("fixture is invalid JSON"),
    ));
    let filesystem = StoreError::Persistence(crate::PersistenceError::Io(std::io::Error::other(
        "/private/user/path",
    )));

    for (error, private_detail) in [
        (&sqlite, "private_table"),
        (&serialization, "private_value"),
        (&filesystem, "/private/user/path"),
    ] {
        let message = error.to_string();
        assert!(message.starts_with("Hull could not"), "{message}");
        assert!(!message.contains(private_detail), "{message}");
        assert!(error.source().is_some());
    }
}
