use std::{
    backtrace::Backtrace,
    fs::{self, OpenOptions},
    io::Write,
    panic::{self, PanicHookInfo},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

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
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        append_panic_record(&log_path, info);
        default_hook(info);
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

    if let Some(parent) = log_path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) else {
        return;
    };
    let _ = file.write_all(record.as_bytes());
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
}
