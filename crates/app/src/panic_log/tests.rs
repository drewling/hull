use super::{
    LOG_FILE, PANIC_BACKTRACE_BYTE_LIMIT, PANIC_RECORD_BYTE_LIMIT, bounded_format, panic_record,
};
#[cfg(unix)]
use super::{PANIC_LOG_FILE_BYTE_LIMIT, ROTATED_LOG_FILE, append_bounded_record};

#[cfg(unix)]
use super::open_private_log;

#[cfg(unix)]
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
};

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
fn rotation_preserves_linked_backups_and_their_targets() {
    for symbolic in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join(LOG_FILE);
        let backup = directory.path().join(ROTATED_LOG_FILE);
        let target = directory.path().join("unrelated.log");
        fs::write(&log, vec![b'x'; PANIC_LOG_FILE_BYTE_LIMIT as usize]).unwrap();
        fs::write(&target, b"untouched").unwrap();
        if symbolic {
            symlink(&target, &backup).unwrap();
        } else {
            fs::hard_link(&target, &backup).unwrap();
        }

        append_bounded_record(&log, b"latest panic\n");

        assert_eq!(
            fs::symlink_metadata(&backup).unwrap().is_symlink(),
            symbolic
        );
        assert_eq!(fs::read(&backup).unwrap(), b"untouched");
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        assert_eq!(fs::read(&log).unwrap(), b"latest panic\n");
    }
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
fn opening_a_linked_panic_log_preserves_its_target() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target.log");
    fs::write(&target, b"untouched").unwrap();
    let symbolic = directory.path().join("symbolic.log");
    let hard = directory.path().join("hard.log");
    symlink(&target, &symbolic).unwrap();
    assert!(open_private_log(&symbolic).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");

    fs::hard_link(&target, &hard).unwrap();
    assert!(open_private_log(&hard).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
}
