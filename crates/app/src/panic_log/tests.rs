use super::{
    LOG_FILE, MAX_MESSAGE_CHARS, PANIC_BACKTRACE_BYTE_LIMIT, PANIC_LOG_FILE_BYTE_LIMIT,
    PANIC_RECORD_BYTE_LIMIT, ROTATED_LOG_FILE, append_bounded_record, bounded_format, panic_record,
    sanitize_message,
};

#[cfg(unix)]
use super::open_private_log;

#[cfg(unix)]
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
};

#[test]
fn sensitive_panic_messages_are_redacted() {
    assert_eq!(
        sanitize_message("request failed with api_key=private-value"),
        "[redacted sensitive panic message]"
    );
}

#[test]
fn panic_messages_are_bounded_by_characters() {
    let message = "🧭".repeat(MAX_MESSAGE_CHARS + 1);

    assert_eq!(
        sanitize_message(&message).chars().count(),
        MAX_MESSAGE_CHARS
    );
}

#[test]
fn panic_backtrace_and_record_are_bounded_by_bytes() {
    let oversized = "🧭".repeat(PANIC_RECORD_BYTE_LIMIT);
    let backtrace = bounded_format(PANIC_BACKTRACE_BYTE_LIMIT, format_args!("{oversized}"));
    let record = panic_record(&oversized, Some((&oversized, 1, 2)), 0, &backtrace);

    assert!(backtrace.len() <= PANIC_BACKTRACE_BYTE_LIMIT);
    assert!(backtrace.ends_with("[truncated]"));
    assert!(record.len() <= PANIC_RECORD_BYTE_LIMIT);
    assert!(record.ends_with("[truncated]"));
}

#[test]
fn panic_hook_redacts_stderr_when_the_log_destination_is_unavailable() {
    const CHILD_DIRECTORY: &str = "HULL_PANIC_LOG_TEST_DIRECTORY";
    if let Some(directory) = std::env::var_os(CHILD_DIRECTORY) {
        super::install(Some(std::path::Path::new(&directory)));
        assert!(std::panic::catch_unwind(|| panic!("token=private-panic-value")).is_err());
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(LOG_FILE)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "panic_log::tests::panic_hook_redacts_stderr_when_the_log_destination_is_unavailable",
            "--nocapture",
        ])
        .env(CHILD_DIRECTORY, directory.path())
        .output()
        .unwrap();

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("[redacted sensitive panic message]"));
    assert!(!stderr.contains("private-panic-value"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("private-panic-value"));
}

#[cfg(unix)]
#[test]
fn new_panic_logs_are_owner_only_before_they_can_be_written() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);

    let mut file = open_private_log(&log_path).unwrap();
    assert_eq!(
        fs::metadata(&log_path).unwrap().permissions().mode() & 0o7777,
        0o600
    );
    file.write_all(b"private record").unwrap();
    assert_eq!(fs::read(log_path).unwrap(), b"private record");
}

#[cfg(unix)]
#[test]
fn permissive_existing_panic_logs_are_restricted_before_append() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    fs::write(&log_path, b"existing record\n").unwrap();
    fs::set_permissions(&log_path, fs::Permissions::from_mode(0o644)).unwrap();

    let mut file = open_private_log(&log_path).unwrap();
    assert_eq!(
        fs::metadata(&log_path).unwrap().permissions().mode() & 0o7777,
        0o600
    );
    file.write_all(b"new record\n").unwrap();
    assert_eq!(
        fs::read(log_path).unwrap(),
        b"existing record\nnew record\n"
    );
}

#[cfg(unix)]
#[test]
fn panic_log_rotates_one_bounded_backup_and_replaces_the_previous_backup() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    let rotated_path = directory.path().join(ROTATED_LOG_FILE);
    let previous_log = vec![b'x'; PANIC_LOG_FILE_BYTE_LIMIT as usize];
    fs::write(&log_path, &previous_log).unwrap();
    fs::write(&rotated_path, b"stale backup").unwrap();

    append_bounded_record(&log_path, b"latest panic\n");

    assert_eq!(fs::read(&rotated_path).unwrap(), previous_log);
    assert_eq!(fs::read(&log_path).unwrap(), b"latest panic\n");
    assert!(fs::metadata(&rotated_path).unwrap().len() <= PANIC_LOG_FILE_BYTE_LIMIT);
    assert!(fs::metadata(&log_path).unwrap().len() <= PANIC_LOG_FILE_BYTE_LIMIT);
    assert!(
        fs::metadata(&rotated_path).unwrap().len() + fs::metadata(&log_path).unwrap().len()
            <= 2 * PANIC_LOG_FILE_BYTE_LIMIT
    );
}

#[cfg(unix)]
#[test]
fn unsafe_rotated_panic_log_symlink_is_preserved_on_rotation_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    let rotated_path = directory.path().join(ROTATED_LOG_FILE);
    let target_path = directory.path().join("unrelated.log");
    fs::write(&log_path, vec![b'x'; PANIC_LOG_FILE_BYTE_LIMIT as usize]).unwrap();
    fs::write(&target_path, b"preserve symlink target").unwrap();
    symlink(&target_path, &rotated_path).unwrap();

    append_bounded_record(&log_path, b"latest panic\n");

    assert!(
        fs::symlink_metadata(&rotated_path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&target_path).unwrap(), b"preserve symlink target");
    assert_eq!(fs::read(&log_path).unwrap(), b"latest panic\n");
}

#[cfg(unix)]
#[test]
fn unsafe_rotated_panic_log_hardlink_is_preserved_on_rotation_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    let rotated_path = directory.path().join(ROTATED_LOG_FILE);
    let linked_path = directory.path().join("unrelated.log");
    fs::write(&log_path, vec![b'x'; PANIC_LOG_FILE_BYTE_LIMIT as usize]).unwrap();
    fs::write(&linked_path, b"preserve hardlink").unwrap();
    fs::hard_link(&linked_path, &rotated_path).unwrap();

    append_bounded_record(&log_path, b"latest panic\n");

    assert_eq!(fs::read(&rotated_path).unwrap(), b"preserve hardlink");
    assert_eq!(fs::read(&linked_path).unwrap(), b"preserve hardlink");
    assert_eq!(fs::read(&log_path).unwrap(), b"latest panic\n");
}

#[cfg(unix)]
#[test]
fn oversized_existing_panic_log_is_truncated_before_the_next_record() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    fs::write(
        &log_path,
        vec![b'x'; PANIC_LOG_FILE_BYTE_LIMIT as usize + 1],
    )
    .unwrap();

    append_bounded_record(&log_path, b"latest panic\n");

    assert_eq!(fs::read(&log_path).unwrap(), b"latest panic\n");
    assert!(fs::metadata(&log_path).unwrap().len() <= PANIC_LOG_FILE_BYTE_LIMIT);
}

#[cfg(unix)]
#[test]
fn oversized_rotated_panic_log_is_truncated_before_append() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    let rotated_path = directory.path().join(ROTATED_LOG_FILE);
    fs::write(&log_path, b"current\n").unwrap();
    fs::write(
        &rotated_path,
        vec![b'x'; PANIC_LOG_FILE_BYTE_LIMIT as usize + 1],
    )
    .unwrap();

    append_bounded_record(&log_path, b"latest\n");

    assert_eq!(fs::read(&log_path).unwrap(), b"current\nlatest\n");
    assert!(fs::read(&rotated_path).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn panic_log_symlinks_are_rejected_without_changing_the_target() {
    let directory = tempfile::tempdir().unwrap();
    let target_path = directory.path().join("target.log");
    let log_path = directory.path().join(LOG_FILE);
    fs::write(&target_path, b"leave unchanged").unwrap();
    symlink(&target_path, &log_path).unwrap();

    assert!(open_private_log(&log_path).is_err());
    assert_eq!(fs::read(target_path).unwrap(), b"leave unchanged");
}

#[cfg(unix)]
#[test]
fn panic_log_hardlinks_are_rejected_before_append() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join(LOG_FILE);
    let linked_path = directory.path().join("unrelated.log");
    fs::write(&log_path, b"leave unchanged").unwrap();
    fs::hard_link(&log_path, &linked_path).unwrap();

    assert!(open_private_log(&log_path).is_err());
    assert_eq!(fs::read(&linked_path).unwrap(), b"leave unchanged");
}
