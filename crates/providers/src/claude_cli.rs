//! Process runner for the user's installed Claude Code CLI.
//!
//! This is intentionally separate from [`crate::Provider`] and its event protocol. Claude Code
//! owns its own agent loop. This runner currently disables all built-in tools and MCP servers,
//! so requests that need tools are rejected before a process is spawned.

use crate::ProviderEffort;
use std::{fmt, path::PathBuf, process::Stdio};
use thiserror::Error;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdout, Command},
    sync::mpsc,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const STDIN_TASK_PROMPT: &str = "Respond to the request provided through standard input.";
const EMPTY_MCP_CONFIG: &str = r#"{"mcpServers":{}}"#;
// `--permission-prompts none` requires Claude Code 2.1.259 or newer.
const MINIMUM_CLI_VERSION: [u64; 3] = [2, 1, 259];
const MAX_CLI_VERSION_OUTPUT_BYTES: usize = 4096;
const PROVIDER_OVERRIDE_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_MANTLE",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AWS_BASE_URL",
    "ANTHROPIC_BEDROCK_BASE_URL",
    "ANTHROPIC_BEDROCK_MANTLE_BASE_URL",
    "ANTHROPIC_FOUNDRY_BASE_URL",
    "ANTHROPIC_FOUNDRY_RESOURCE",
    "ANTHROPIC_VERTEX_BASE_URL",
    "AWS_BEARER_TOKEN_BEDROCK",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
];

/// Starts the installed Claude Code CLI without exposing its agent loop as a Hull `Provider`.
#[derive(Clone)]
pub struct ClaudeCliRunner {
    executable: PathBuf,
}

impl Default for ClaudeCliRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeCliRunner {
    /// Uses `claude` resolved from the process `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_executable("claude")
    }

    /// Uses an explicitly selected executable. This does not inspect or collect CLI credentials.
    #[must_use]
    pub fn with_executable(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
        }
    }

    /// Starts one no-tool CLI turn and returns its incremental event receiver.
    ///
    /// The prompt is written through stdin, never placed in argv. The command disables built-in
    /// tools, uses an empty strict MCP config, ignores project/user settings with restricted mode,
    /// and does not persist a CLI session. It uses the CLI's existing local authentication state.
    /// Known environment variables that can change authentication, backend, or endpoint are
    /// checked for presence only and rejected. Their values are never read or copied into errors.
    /// Cancelling terminates and reaps the local child, but cannot prove that remote inference
    /// stopped. Dropping the run requests cancellation; await [`ClaudeCliRun::finish`] when local
    /// process reaping must be observed.
    ///
    /// # Errors
    /// Returns an error before spawning if the request is invalid, requests tools, or the process
    /// cannot be started.
    pub async fn start(
        &self,
        request: ClaudeCliRequest,
        cancellation: CancellationToken,
    ) -> Result<ClaudeCliRun, ClaudeCliError> {
        validate_request(&request)?;
        if let Some(name) = find_provider_override(|name| std::env::var_os(name).is_some()) {
            return Err(ClaudeCliError::ProviderOverridePresent { name });
        }
        if cancellation.is_cancelled() {
            return Err(ClaudeCliError::Cancelled);
        }
        self.check_version(&cancellation).await?;
        if cancellation.is_cancelled() {
            return Err(ClaudeCliError::Cancelled);
        }

        let mut command = Command::new(&self.executable);
        command
            .arg("--print")
            .arg(STDIN_TASK_PROMPT)
            .arg("--output-format")
            .arg("stream-json")
            .arg("--verbose")
            .arg("--include-partial-messages")
            .arg("--tools")
            .arg("")
            .arg("--strict-mcp-config")
            .arg("--mcp-config")
            .arg(EMPTY_MCP_CONFIG)
            .arg("--restricted")
            .arg("--permission-prompts")
            .arg("none")
            .arg("--no-session-persistence")
            .arg("--model")
            .arg(&request.model)
            .current_dir(&request.working_directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if let Some(effort) = request.effort {
            command.arg("--effort").arg(effort.as_str());
        }

        let mut child = command.spawn().map_err(ClaudeCliError::Spawn)?;
        let stdin = child.stdin.take().ok_or(ClaudeCliError::MissingPipe)?;
        let stdout = child.stdout.take().ok_or(ClaudeCliError::MissingPipe)?;
        let stderr = child.stderr.take().ok_or(ClaudeCliError::MissingPipe)?;
        let (events_tx, events_rx) = mpsc::channel(32);
        let worker_cancel = cancellation.clone();
        let prompt = request.prompt;
        let worker = tokio::spawn(async move {
            supervise(
                &mut child,
                stdin,
                stdout,
                stderr,
                prompt,
                events_tx,
                worker_cancel,
            )
            .await
        });

        Ok(ClaudeCliRun {
            events: events_rx,
            worker: Some(worker),
            cancellation,
            finished: false,
        })
    }

    async fn check_version(&self, cancellation: &CancellationToken) -> Result<(), ClaudeCliError> {
        let mut child = Command::new(&self.executable)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(ClaudeCliError::Spawn)?;
        let stdout = child.stdout.take().ok_or(ClaudeCliError::MissingPipe)?;
        let probe = async {
            let mut output = Vec::with_capacity(MAX_CLI_VERSION_OUTPUT_BYTES + 1);
            let mut stdout = stdout.take((MAX_CLI_VERSION_OUTPUT_BYTES + 1) as u64);
            stdout
                .read_to_end(&mut output)
                .await
                .map_err(ClaudeCliError::Io)?;
            if output.len() > MAX_CLI_VERSION_OUTPUT_BYTES {
                return Ok((output, None));
            }
            let status = child.wait().await.map_err(ClaudeCliError::Io)?;
            Ok::<_, ClaudeCliError>((output, Some(status)))
        };
        let (output, status) = tokio::select! {
            biased;
            () = cancellation.cancelled() => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(ClaudeCliError::Cancelled);
            }
            result = probe => match result {
                Ok(result) => result,
                Err(error) => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    return Err(error);
                }
            }
        };
        if output.len() > MAX_CLI_VERSION_OUTPUT_BYTES {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(ClaudeCliError::UnsupportedVersion);
        }
        let Some(status) = status else {
            return Err(ClaudeCliError::UnsupportedVersion);
        };
        if !status.success()
            || parse_cli_version(&String::from_utf8_lossy(&output))
                .is_none_or(|version| version < MINIMUM_CLI_VERSION)
        {
            return Err(ClaudeCliError::UnsupportedVersion);
        }
        Ok(())
    }
}

/// A single CLI turn's input. Tool requests are deliberately represented so callers receive an
/// explicit unsupported-capability error instead of accidentally running a no-tool turn.
pub struct ClaudeCliRequest {
    pub prompt: String,
    pub working_directory: PathBuf,
    pub model: String,
    pub effort: Option<ProviderEffort>,
    pub tools: Vec<String>,
}

/// Incremental output from the CLI. The final result is authoritative and may overlap the text
/// already delivered in deltas. Consumers should reconcile it rather than append it blindly.
pub enum ClaudeCliEvent {
    TextDelta(String),
    Result(ClaudeCliResult),
}

/// The final CLI result record, emitted before process-exit validation completes.
pub struct ClaudeCliResult {
    pub text: String,
    pub session_id: Option<String>,
    pub subtype: Option<String>,
    pub is_error: bool,
}

/// Owns the stream and supervisor task for one CLI process.
pub struct ClaudeCliRun {
    events: mpsc::Receiver<ClaudeCliEvent>,
    worker: Option<JoinHandle<Result<(), ClaudeCliError>>>,
    cancellation: CancellationToken,
    finished: bool,
}

impl ClaudeCliRun {
    /// Receives the next incremental CLI event, or `None` after output has closed.
    pub async fn next_event(&mut self) -> Option<ClaudeCliEvent> {
        self.events.recv().await
    }

    /// Requests process cancellation. Call [`Self::finish`] afterward to wait for child reaping.
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    /// Drains any unread events and waits for the supervisor to validate the result and reap the
    /// child. A successful process exit alone is not sufficient: a non-error final result record
    /// must also have been received.
    ///
    /// # Errors
    /// Returns the child I/O, protocol, cancellation, unsuccessful-exit, or worker-join error.
    pub async fn finish(mut self) -> Result<(), ClaudeCliError> {
        while self.events.recv().await.is_some() {}
        let result = match self.worker.take() {
            Some(worker) => worker.await.map_err(ClaudeCliError::Worker)?,
            None => Err(ClaudeCliError::WorkerUnavailable),
        };
        self.finished = true;
        result
    }
}

impl Drop for ClaudeCliRun {
    fn drop(&mut self) {
        if !self.finished {
            self.cancellation.cancel();
        }
    }
}

#[derive(Error)]
#[non_exhaustive]
pub enum ClaudeCliError {
    #[error("Claude CLI request is invalid")]
    InvalidRequest,
    #[error("Claude CLI tool execution is not available on this route")]
    UnsupportedTools,
    #[error("Claude CLI provider override is set in environment variable {name}")]
    ProviderOverridePresent { name: &'static str },
    #[error(
        "Claude CLI version is too old or could not be determined; version 2.1.259 or newer is required"
    )]
    UnsupportedVersion,
    #[error("Claude CLI attempted to emit a tool call while tools were disabled")]
    UnexpectedToolCall,
    #[error("Claude CLI output was invalid or incomplete")]
    InvalidOutput,
    #[error("Claude CLI returned an error result")]
    ReportedFailure,
    #[error("Claude CLI exited unsuccessfully (code {code:?})")]
    UnsuccessfulExit { code: Option<i32> },
    #[error("Claude CLI exited without a final result record")]
    MissingResult,
    #[error("Claude CLI request was cancelled")]
    Cancelled,
    #[error("Claude CLI process was interrupted because its event receiver was dropped")]
    ReceiverDropped,
    #[error("Claude CLI process could not be started")]
    Spawn(#[source] std::io::Error),
    #[error("Claude CLI process I/O failed")]
    Io(#[source] std::io::Error),
    #[error("Claude CLI worker failed")]
    Worker(#[source] tokio::task::JoinError),
    #[error("Claude CLI worker is unavailable")]
    WorkerUnavailable,
    #[error("Claude CLI process did not provide the requested pipes")]
    MissingPipe,
}

impl fmt::Debug for ClaudeCliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("ClaudeCliError")
            .field(&self.to_string())
            .finish()
    }
}

fn validate_request(request: &ClaudeCliRequest) -> Result<(), ClaudeCliError> {
    if request.prompt.trim().is_empty() || request.model.trim().is_empty() {
        return Err(ClaudeCliError::InvalidRequest);
    }
    if !request.tools.is_empty() {
        return Err(ClaudeCliError::UnsupportedTools);
    }
    Ok(())
}

fn find_provider_override(is_present: impl Fn(&str) -> bool) -> Option<&'static str> {
    PROVIDER_OVERRIDE_ENV
        .iter()
        .copied()
        .find(|name| is_present(name))
}

fn parse_cli_version(output: &str) -> Option<[u64; 3]> {
    let version = output.split_whitespace().next()?;
    let mut components = version.split('.');
    let major = components.next()?.parse().ok()?;
    let minor = components.next()?.parse().ok()?;
    let patch = components.next()?.parse().ok()?;
    if components.next().is_some() {
        return None;
    }
    Some([major, minor, patch])
}

async fn supervise(
    child: &mut Child,
    stdin: tokio::process::ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
    prompt: String,
    events: mpsc::Sender<ClaudeCliEvent>,
    cancellation: CancellationToken,
) -> Result<(), ClaudeCliError> {
    let mut reader = BufReader::new(stdout).lines();
    let mut stderr = stderr;
    let mut stderr_buffer = [0_u8; 4096];
    let mut stderr_open = true;
    let mut stdout_open = true;
    let mut prompt_writer = Box::pin(async move {
        let mut stdin = stdin;
        stdin.write_all(prompt.as_bytes()).await
    });
    let mut prompt_done = false;
    let mut prompt_error = None;
    let mut status = None;
    let mut final_result_is_error = None;
    let mut protocol_error = None;

    let interrupted = loop {
        if status.is_some() && !stdout_open && !stderr_open && prompt_done {
            break None;
        }

        tokio::select! {
            biased;
            () = cancellation.cancelled() => break Some(ClaudeCliError::Cancelled),
            () = events.closed() => break Some(ClaudeCliError::ReceiverDropped),
            line = reader.next_line(), if stdout_open => {
                match line {
                    Ok(Some(line)) => {
                        if protocol_error.is_none() {
                            match decode_event(&line, &mut final_result_is_error) {
                                Ok(Some(event)) => {
                                    tokio::select! {
                                        biased;
                                        () = cancellation.cancelled() => {
                                            break Some(ClaudeCliError::Cancelled);
                                        }
                                        result = events.send(event) => {
                                            if result.is_err() {
                                                break Some(ClaudeCliError::ReceiverDropped);
                                            }
                                        }
                                    }
                                }
                                Ok(None) => {}
                                Err(error) => protocol_error = Some(error),
                            }
                        }
                    }
                    Ok(None) => stdout_open = false,
                    Err(error) => {
                        protocol_error = Some(ClaudeCliError::Io(error));
                        stdout_open = false;
                    }
                }
            }
            read = stderr.read(&mut stderr_buffer), if stderr_open => {
                match read {
                    Ok(0) => stderr_open = false,
                    Ok(_) => {},
                    Err(error) => {
                        protocol_error = Some(ClaudeCliError::Io(error));
                        stderr_open = false;
                    }
                }
            }
            write = &mut prompt_writer, if !prompt_done => {
                prompt_done = true;
                if let Err(error) = write {
                    prompt_error = Some(error);
                }
            }
            waited = child.wait(), if status.is_none() => {
                match waited {
                    Ok(exit_status) => status = Some(exit_status),
                    Err(error) => break Some(ClaudeCliError::Io(error)),
                }
            }
        }
    };

    if let Some(error) = interrupted {
        let _ = child.start_kill();
        let _ = child.wait().await;
        return Err(error);
    }

    let status = status.ok_or(ClaudeCliError::InvalidOutput)?;
    if !status.success() {
        return Err(ClaudeCliError::UnsuccessfulExit {
            code: status.code(),
        });
    }
    if let Some(error) = prompt_error {
        return Err(ClaudeCliError::Io(error));
    }
    if let Some(error) = protocol_error {
        return Err(error);
    }
    let is_error = final_result_is_error.ok_or(ClaudeCliError::MissingResult)?;
    if is_error {
        return Err(ClaudeCliError::ReportedFailure);
    }
    Ok(())
}

fn decode_event(
    line: &str,
    final_result_is_error: &mut Option<bool>,
) -> Result<Option<ClaudeCliEvent>, ClaudeCliError> {
    let value: serde_json::Value =
        serde_json::from_str(line).map_err(|_| ClaudeCliError::InvalidOutput)?;
    let event_type = value.get("type").and_then(serde_json::Value::as_str);
    if event_type == Some("assistant")
        && contains_tool_use(
            value
                .get("message")
                .and_then(|message| message.get("content")),
        )
    {
        return Err(ClaudeCliError::UnexpectedToolCall);
    }
    match event_type {
        Some("stream_event") => {
            let event = value.get("event").ok_or(ClaudeCliError::InvalidOutput)?;
            if event.get("type").and_then(serde_json::Value::as_str) == Some("content_block_start")
                && event
                    .get("content_block")
                    .and_then(|block| block.get("type"))
                    .and_then(serde_json::Value::as_str)
                    == Some("tool_use")
            {
                return Err(ClaudeCliError::UnexpectedToolCall);
            }
            let delta = event.get("delta");
            if delta
                .and_then(|value| value.get("type"))
                .and_then(serde_json::Value::as_str)
                == Some("text_delta")
            {
                let text = delta
                    .and_then(|value| value.get("text"))
                    .and_then(serde_json::Value::as_str)
                    .ok_or(ClaudeCliError::InvalidOutput)?;
                return Ok(Some(ClaudeCliEvent::TextDelta(text.to_owned())));
            }
            Ok(None)
        }
        Some("result") => {
            if final_result_is_error.is_some() {
                return Err(ClaudeCliError::InvalidOutput);
            }
            let result = value
                .get("result")
                .and_then(serde_json::Value::as_str)
                .ok_or(ClaudeCliError::InvalidOutput)?;
            let is_error = value
                .get("is_error")
                .and_then(serde_json::Value::as_bool)
                .ok_or(ClaudeCliError::InvalidOutput)?;
            let session_id = value
                .get("session_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let subtype = value
                .get("subtype")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let result = ClaudeCliResult {
                text: result.to_owned(),
                session_id,
                subtype,
                is_error,
            };
            *final_result_is_error = Some(result.is_error);
            Ok(Some(ClaudeCliEvent::Result(result)))
        }
        _ => Ok(None),
    }
}

fn contains_tool_use(content: Option<&serde_json::Value>) -> bool {
    content
        .and_then(serde_json::Value::as_array)
        .is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block.get("type").and_then(serde_json::Value::as_str) == Some("tool_use")
            })
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ClaudeCliError, ClaudeCliEvent, ClaudeCliRequest, ClaudeCliRunner};
    use crate::ProviderEffort;
    use std::{
        error::Error as StdError,
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        time::Duration,
    };
    use tokio_util::sync::CancellationToken;

    fn fake_cli(directory: &Path, script: &str) -> PathBuf {
        fake_cli_with_version(directory, "2.1.280 (Claude Code)", script)
    }

    fn fake_cli_with_version(directory: &Path, version: &str, script: &str) -> PathBuf {
        fake_cli_with_version_script(
            directory,
            &format!("printf '%s\\n' '{version}'; exit 0"),
            script,
        )
    }

    fn fake_cli_with_version_script(
        directory: &Path,
        version_script: &str,
        script: &str,
    ) -> PathBuf {
        let path = directory.join("fake-claude");
        fs::write(
            &path,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n{version_script}\nfi\n{script}\n"
            ),
        )
        .expect("write fake CLI");
        let mut permissions = fs::metadata(&path).expect("stat fake CLI").permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&path, permissions).expect("make fake CLI executable");
        path
    }

    fn request(working_directory: PathBuf) -> ClaudeCliRequest {
        ClaudeCliRequest {
            prompt: "say hello safely".to_owned(),
            working_directory,
            model: "sonnet".to_owned(),
            effort: Some(ProviderEffort::Low),
            tools: Vec::new(),
        }
    }

    #[tokio::test]
    async fn cli_streams_text_then_requires_a_successful_final_result_and_exit() {
        let directory = tempfile::tempdir().expect("tempdir");
        let prompt_capture = directory.path().join("prompt.txt");
        let args_capture = directory.path().join("args.txt");
        let script = format!(
            "printf '%s\\n' \"$@\" > '{}'\n\
             printf '%s' \"$(cat)\" > '{}'\n\
             printf '%s\\n' '{{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"hi\"}}}}}}'\n\
             printf '%s\\n' '{{\"type\":\"result\",\"is_error\":false,\"subtype\":\"success\",\"result\":\"hi\",\"session_id\":\"fixture-session\"}}'",
            args_capture.display(),
            prompt_capture.display()
        );
        let executable = fake_cli(directory.path(), &script);
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut run = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await
            .expect("start fake CLI");

        let mut saw_delta = false;
        let mut saw_result = false;
        while let Some(event) = run.next_event().await {
            match event {
                ClaudeCliEvent::TextDelta(text) => saw_delta = text == "hi",
                ClaudeCliEvent::Result(result) => {
                    saw_result = result.text == "hi"
                        && result.session_id.as_deref() == Some("fixture-session")
                        && !result.is_error;
                }
            }
        }
        run.finish()
            .await
            .expect("successful result and process exit");

        assert!(saw_delta);
        assert!(saw_result);
        assert_eq!(
            fs::read_to_string(prompt_capture).expect("captured stdin"),
            "say hello safely"
        );
        let args = fs::read_to_string(args_capture).expect("captured arguments");
        assert!(args.contains("--strict-mcp-config\n"));
        assert!(args.contains("--tools\n\n"));
        assert!(args.contains(super::EMPTY_MCP_CONFIG));
        assert!(!args.contains("say hello safely"));
    }

    #[tokio::test]
    async fn cli_rejects_tools_before_spawning_a_process() {
        let directory = tempfile::tempdir().expect("tempdir");
        let marker = directory.path().join("spawned");
        let executable = fake_cli(directory.path(), &format!("touch '{}'", marker.display()));
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut request = request(directory.path().to_owned());
        request.tools.push("hull__write_file".to_owned());

        let error = runner
            .start(request, CancellationToken::new())
            .await
            .err()
            .expect("tool request must be rejected");

        assert!(matches!(error, ClaudeCliError::UnsupportedTools));
        assert!(!marker.exists());
    }

    #[test]
    fn cli_preflight_detects_provider_overrides_without_reading_values() {
        let found = super::find_provider_override(|name| name == "ANTHROPIC_API_KEY");
        assert_eq!(found, Some("ANTHROPIC_API_KEY"));
        assert_eq!(super::find_provider_override(|_| false), None);
    }

    #[test]
    fn cli_preflight_accepts_only_parseable_supported_versions() {
        assert_eq!(
            super::parse_cli_version("2.1.280 (Claude Code)"),
            Some([2, 1, 280])
        );
        assert!(super::parse_cli_version("2.1.258").unwrap() < super::MINIMUM_CLI_VERSION);
        assert_eq!(super::parse_cli_version("Claude Code"), None);
        assert_eq!(super::parse_cli_version("2.1"), None);
    }

    #[test]
    fn cli_error_hides_cause_from_debug_and_display_but_retains_source() {
        let sentinel = "private-cli-diagnostic-sentinel";
        let error = ClaudeCliError::Io(std::io::Error::other(sentinel));
        let display = error.to_string();
        let debug = format!("{error:?}");

        assert!(!display.contains(sentinel));
        assert!(!debug.contains(sentinel));
        assert_eq!(
            StdError::source(&error).map(ToString::to_string).as_deref(),
            Some(sentinel)
        );
    }

    #[tokio::test]
    async fn cli_requires_result_and_successful_process_exit() {
        let directory = tempfile::tempdir().expect("tempdir");
        let executable = fake_cli(directory.path(), "exit 7");
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut run = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await
            .expect("start fake CLI");
        while run.next_event().await.is_some() {}
        assert!(matches!(
            run.finish().await,
            Err(ClaudeCliError::UnsuccessfulExit { code: Some(7) })
        ));

        let executable = fake_cli(
            directory.path(),
            "printf '%s\\n' '{\"type\":\"assistant\",\"message\":{\"content\":[]}}'",
        );
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut run = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await
            .expect("start fake CLI");
        while run.next_event().await.is_some() {}
        assert!(matches!(
            run.finish().await,
            Err(ClaudeCliError::MissingResult)
        ));
    }

    #[tokio::test]
    async fn cli_rejects_error_results_and_unexpected_tool_calls() {
        let directory = tempfile::tempdir().expect("tempdir");
        let executable = fake_cli(
            directory.path(),
            "printf '%s\\n' '{\"type\":\"result\",\"is_error\":true,\"result\":\"failed\"}'",
        );
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut run = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await
            .expect("start fake CLI");
        while run.next_event().await.is_some() {}
        assert!(matches!(
            run.finish().await,
            Err(ClaudeCliError::ReportedFailure)
        ));

        let executable = fake_cli(
            directory.path(),
            "printf '%s\\n' '{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_start\",\"content_block\":{\"type\":\"tool_use\",\"name\":\"Bash\"}}}'",
        );
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut run = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await
            .expect("start fake CLI");
        while run.next_event().await.is_some() {}
        assert!(matches!(
            run.finish().await,
            Err(ClaudeCliError::UnexpectedToolCall)
        ));

        let executable = fake_cli(
            directory.path(),
            "printf '%s\\n' '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{}}]}}'",
        );
        let runner = ClaudeCliRunner::with_executable(executable);
        let mut run = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await
            .expect("start fake CLI");
        while run.next_event().await.is_some() {}
        assert!(matches!(
            run.finish().await,
            Err(ClaudeCliError::UnexpectedToolCall)
        ));
    }

    #[tokio::test]
    async fn cli_cancellation_kills_and_reaps_the_process() {
        let directory = tempfile::tempdir().expect("tempdir");
        let executable = fake_cli(directory.path(), "exec /bin/sleep 30");
        let runner = ClaudeCliRunner::with_executable(executable);
        let cancellation = CancellationToken::new();
        let mut run = runner
            .start(request(directory.path().to_owned()), cancellation.clone())
            .await
            .expect("start fake CLI");
        tokio::time::sleep(Duration::from_millis(40)).await;
        cancellation.cancel();
        while run.next_event().await.is_some() {}

        let finish = tokio::time::timeout(Duration::from_secs(2), run.finish())
            .await
            .expect("cancelled process should be reaped promptly");
        assert!(matches!(finish, Err(ClaudeCliError::Cancelled)));
    }

    #[tokio::test]
    async fn cli_cancellation_kills_and_reaps_a_hanging_version_probe() {
        let directory = tempfile::tempdir().expect("tempdir");
        let pid_path = directory.path().join("version-pid");
        let executable = fake_cli_with_version_script(
            directory.path(),
            &format!(
                "printf '%s\\n' \"$$\" > '{}'; exec /bin/sleep 30",
                pid_path.display()
            ),
            "exit 0",
        );
        let runner = ClaudeCliRunner::with_executable(executable);
        let cancellation = CancellationToken::new();
        let start_cancel = cancellation.clone();
        let start = tokio::spawn(async move {
            runner
                .start(request(directory.path().to_owned()), start_cancel)
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            while !pid_path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("version process should start");
        let pid = fs::read_to_string(&pid_path)
            .expect("version pid")
            .trim()
            .parse::<libc::pid_t>()
            .expect("valid version process id");
        cancellation.cancel();

        let result = tokio::time::timeout(Duration::from_secs(2), start)
            .await
            .expect("cancelled start should return promptly")
            .expect("start task should join");
        assert!(matches!(result, Err(ClaudeCliError::Cancelled)));
        // SAFETY: signal 0 only checks whether this child PID still exists.
        let process_exists = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!process_exists, "version process should be reaped");
    }

    #[tokio::test]
    async fn cli_rejects_oversized_version_output_without_starting_turn() {
        let directory = tempfile::tempdir().expect("tempdir");
        let marker = directory.path().join("turn-started");
        let executable = fake_cli_with_version_script(
            directory.path(),
            "yes x | head -c 4097; exit 0",
            &format!("touch '{}'", marker.display()),
        );
        let runner = ClaudeCliRunner::with_executable(executable);
        let result = runner
            .start(
                request(directory.path().to_owned()),
                CancellationToken::new(),
            )
            .await;
        assert!(matches!(result, Err(ClaudeCliError::UnsupportedVersion)));
        assert!(!marker.exists());
    }
}
