use std::{
    backtrace::Backtrace,
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    panic::{self, PanicHookInfo},
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};

const LOG_FILE: &str = "hull-panic.log";
const ROTATED_LOG_FILE: &str = "hull-panic.log.1";
const MAX_MESSAGE_CHARS: usize = 2_048;
const PANIC_BACKTRACE_BYTE_LIMIT: usize = 32 * 1024;
const PANIC_RECORD_BYTE_LIMIT: usize = 48 * 1024;
const PANIC_LOG_FILE_BYTE_LIMIT: u64 = 128 * 1024;
const TRUNCATION_MARKER: &str = "\n[truncated]";
static PANIC_LOG_LOCK: Mutex<()> = Mutex::new(());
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
    let location = info
        .location()
        .map(|location| (location.file(), location.line(), location.column()));
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let backtrace = Backtrace::force_capture();
    let backtrace = bounded_format(PANIC_BACKTRACE_BYTE_LIMIT, format_args!("{backtrace}"));
    let record = panic_record(&message, location, timestamp, &backtrace);
    // The default hook prints the unsanitized payload; reporting IO failures could panic again.
    io::stderr().lock().write_all(record.as_bytes()).ok();
    append_bounded_record(log_path, record.as_bytes());
}

struct BoundedText {
    text: String,
    limit: usize,
    truncated: bool,
}

impl BoundedText {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            truncated: false,
        }
    }

    fn finish(mut self) -> String {
        if self.truncated {
            self.text.push_str(TRUNCATION_MARKER);
        }
        self.text
    }
}

impl fmt::Write for BoundedText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self.truncated {
            return Ok(());
        }
        let content_limit = self.limit.saturating_sub(TRUNCATION_MARKER.len());
        let remaining = content_limit.saturating_sub(self.text.len());
        if value.len() <= remaining {
            self.text.push_str(value);
        } else {
            let end = value
                .char_indices()
                .take_while(|(start, character)| start + character.len_utf8() <= remaining)
                .map(|(start, character)| start + character.len_utf8())
                .last()
                .unwrap_or(0);
            self.text.push_str(&value[..end]);
            self.truncated = true;
        }
        Ok(())
    }
}

fn bounded_format(limit: usize, arguments: fmt::Arguments<'_>) -> String {
    let mut text = BoundedText::new(limit);
    if fmt::write(&mut text, arguments).is_err() {
        return text.finish();
    }
    text.finish()
}

fn panic_record(
    message: &str,
    location: Option<(&str, u32, u32)>,
    timestamp: u64,
    backtrace: &str,
) -> String {
    let mut record = BoundedText::new(PANIC_RECORD_BYTE_LIMIT);
    let location_write = if let Some((file, line, column)) = location {
        fmt::write(
            &mut record,
            format_args!(
                "\n--- Hull panic at unix time {timestamp} ---\nmessage: {message}\nlocation: {file}:{line}:{column}"
            ),
        )
    } else {
        fmt::write(
            &mut record,
            format_args!(
                "\n--- Hull panic at unix time {timestamp} ---\nmessage: {message}\nlocation: unavailable"
            ),
        )
    };
    if location_write.is_err() {
        return record.finish();
    }
    if fmt::write(&mut record, format_args!("\nbacktrace:\n{backtrace}\n")).is_err() {
        return record.finish();
    }
    record.finish()
}

fn append_bounded_record(log_path: &Path, record: &[u8]) {
    let _guard = PANIC_LOG_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(parent) = log_path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let Ok(mut file) = open_private_log(log_path) else {
        return;
    };
    let rotated_log_is_safe = bound_rotated_log(log_path).is_ok();
    let Ok(current_size) = file.metadata().map(|metadata| metadata.len()) else {
        return;
    };
    if current_size.saturating_add(record.len() as u64) <= PANIC_LOG_FILE_BYTE_LIMIT {
        // Panic-hook diagnostics must not recurse when their destination fails.
        file.write_all(record).ok();
        return;
    }

    let rotated_path = log_path.with_file_name(ROTATED_LOG_FILE);
    if current_size <= PANIC_LOG_FILE_BYTE_LIMIT
        && rotated_log_is_safe
        && fs::rename(log_path, rotated_path).is_ok()
    {
        drop(file);
        if let Ok(mut fresh_file) = open_private_log(log_path) {
            // Panic-hook diagnostics must not recurse when their destination fails.
            fresh_file.write_all(record).ok();
        }
    } else if file.set_len(0).is_ok() {
        // Discard an oversized previous file or recover if rotation is unavailable.
        file.write_all(record).ok();
    }
}

fn bound_rotated_log(log_path: &Path) -> io::Result<()> {
    let rotated_path = log_path.with_file_name(ROTATED_LOG_FILE);
    match fs::symlink_metadata(&rotated_path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let rotated_file = open_private_log(&rotated_path)?;
    if rotated_file.metadata()?.len() > PANIC_LOG_FILE_BYTE_LIMIT {
        // Older oversized backups are private and owned before being truncated.
        rotated_file.set_len(0)?;
    }
    Ok(())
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

#[cfg(windows)]
fn open_private_log(log_path: &Path) -> io::Result<fs::File> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let parent = log_path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // The profile guard verifies that this log inherits an owner-private data root.
    let guard = hull_runtime::update::windows_transaction::prepare_private_data_root(parent)?;
    guard.verify_private()?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(log_path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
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
mod tests;
