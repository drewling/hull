use std::{
    backtrace::Backtrace,
    fs::{self, OpenOptions},
    io::{self, Write},
    panic::{self, PanicHookInfo},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

const LOG_FILE: &str = "hull-panic.log";
const MAX_MESSAGE_CHARS: usize = 2_048;
const SENSITIVE_MARKERS: [&str; 13] = [
    "api_key",
    "api-key",
    "token",
    "secret",
    "password",
    "authorization",
    "bearer ",
    "cookie",
    "credential",
    "private key",
    "ghp_",
    "github_pat_",
    "sk-",
];

pub(crate) fn install(data_dir: Option<&Path>) {
    let Some(log_path) = data_dir.map(|directory| directory.join(LOG_FILE)) else {
        return;
    };
    panic::set_hook(Box::new(move |info| {
        append_panic_record(&log_path, info);
    }));
}

fn append_panic_record(log_path: &Path, info: &PanicHookInfo<'_>) {
    let message = panic_message(info);
    let location = info.location().map_or_else(
        || "unavailable".to_owned(),
        |location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        },
    );
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let backtrace = Backtrace::force_capture();
    let record = format!(
        "\n--- Hull panic at unix time {timestamp} ---\nmessage: {message}\nlocation: {location}\nbacktrace:\n{backtrace}\n"
    );
    // The default hook prints the unsanitized payload; reporting IO failures could panic again.
    io::stderr().lock().write_all(record.as_bytes()).ok();

    if let Some(parent) = log_path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let Ok(mut file) = open_private_log(log_path) else {
        return;
    };
    // Panic-hook diagnostics must not recurse when their destination fails.
    file.write_all(record.as_bytes()).ok();
}

#[cfg(unix)]
fn effective_uid() -> u32 {
    // SAFETY: geteuid takes no pointers and has no memory-safety preconditions.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn open_private_log(log_path: &Path) -> io::Result<fs::File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(log_path)?;

    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != effective_uid() || metadata.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "panic log is not an owned regular file",
        ));
    }

    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != effective_uid()
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o7777 != 0o600
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "panic log permissions could not be verified",
        ));
    }

    Ok(file)
}

#[cfg(not(unix))]
fn open_private_log(_log_path: &Path) -> io::Result<fs::File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "owner-only panic logs are not supported on this platform",
    ))
}

fn panic_message(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&'static str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");

    sanitize_message(message)
}

fn sanitize_message(message: &str) -> String {
    let message: String = message.chars().take(MAX_MESSAGE_CHARS).collect();
    let lower = message.to_ascii_lowercase();
    if SENSITIVE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return "[redacted sensitive panic message]".to_owned();
    }

    message
}

#[cfg(test)]
mod tests {
    use super::{MAX_MESSAGE_CHARS, sanitize_message};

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
    fn panic_hook_redacts_stderr_when_the_log_destination_is_unavailable() {
        const CHILD_DIRECTORY: &str = "HULL_PANIC_LOG_TEST_DIRECTORY";
        if let Some(directory) = std::env::var_os(CHILD_DIRECTORY) {
            super::install(Some(std::path::Path::new(&directory)));
            assert!(std::panic::catch_unwind(|| panic!("token=private-panic-value")).is_err());
            return;
        }

        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join(super::LOG_FILE)).unwrap();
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
        let log_path = directory.path().join("hull-panic.log");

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
        let log_path = directory.path().join("hull-panic.log");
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
    fn panic_log_symlinks_are_rejected_without_changing_the_target() {
        let directory = tempfile::tempdir().unwrap();
        let target_path = directory.path().join("target.log");
        let log_path = directory.path().join("hull-panic.log");
        fs::write(&target_path, b"leave unchanged").unwrap();
        symlink(&target_path, &log_path).unwrap();

        assert!(open_private_log(&log_path).is_err());
        assert_eq!(fs::read(target_path).unwrap(), b"leave unchanged");
    }

    #[cfg(unix)]
    #[test]
    fn panic_log_hardlinks_are_rejected_before_append() {
        let directory = tempfile::tempdir().unwrap();
        let log_path = directory.path().join("hull-panic.log");
        let linked_path = directory.path().join("unrelated.log");
        fs::write(&log_path, b"leave unchanged").unwrap();
        fs::hard_link(&log_path, &linked_path).unwrap();

        assert!(open_private_log(&log_path).is_err());
        assert_eq!(fs::read(&linked_path).unwrap(), b"leave unchanged");
    }
}
