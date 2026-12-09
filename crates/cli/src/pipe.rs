//! One-shot CLI pipe execution, foreground lifecycle, and output formatting.

use super::{
    CliError, Path, ProjectId, ROSTER_LIMIT, RunId, Runtime, SeatId, ShutdownMode, json_error,
    parse_id, send, transcript,
};
use fs4::FileExt;
use hull_core::UsageTotals;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    future::Future,
    io,
    time::Duration,
};

pub(super) async fn wait_for_foreground_tick_or_shutdown(
    shutdown: impl Future<Output = io::Result<()>>,
) -> Result<bool, CliError> {
    tokio::select! {
        result = shutdown => {
            result.map_err(|error| CliError(format!("wait for interrupt: {error}")))?;
            Ok(false)
        }
        () = tokio::time::sleep(Duration::from_secs(5)) => Ok(true),
    }
}

async fn wait_for_foreground_tick_or_idle_or_shutdown(
    shutdown: impl Future<Output = io::Result<()>>,
    idle_remaining: Duration,
) -> Result<bool, CliError> {
    tokio::select! {
        result = shutdown => {
            result.map_err(|error| CliError(format!("wait for interrupt: {error}")))?;
            Ok(false)
        }
        () = tokio::time::sleep(Duration::from_secs(5)) => Ok(true),
        () = tokio::time::sleep(idle_remaining) => Ok(false),
    }
}

/// Runs one prompt to completion on the dedicated CLI seat and returns only transcript content.
///
/// # Errors
/// Returns an error when the seat, provider route, generation, or transcript cannot be read.
pub async fn run_pipe_prompt(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    artifact_root: &Path,
    prompt: &str,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<Value, CliError> {
    if super::is_init_request(prompt) {
        return super::init::dispatch(runtime, project, None, prompt).await;
    }
    if super::is_help_request(prompt) {
        return super::help::dispatch(runtime, project, None, prompt).await;
    }
    let route_config = super::load_host_routes(data_dir).await?;
    let default_route = route_config.default_route.as_ref().ok_or_else(|| {
        CliError(
            "No provider route is configured. Add one in Settings > Providers, then retry.".into(),
        )
    })?;
    let summary = route_config
        .route_summaries
        .iter()
        .find(|summary| &summary.id == default_route)
        .ok_or_else(|| CliError("the default provider route is not available".into()))?;
    if !summary.has_credential_metadata && !summary.allows_keyless {
        return Err(CliError(format!(
            "Sign in to {} to start work.",
            summary.provider_name
        )));
    }
    let seat = runtime
        .ensure_native_seat_for_start(hull_runtime::EnsureNativeSeatForStart {
            project,
            candidate_seat: SeatId::new(),
            explicitly_selected_seat: None,
        })
        .await?;
    let before_usage = pipe_seat_usage(runtime, project, seat).await?;
    let command = super::CliCommand::SeatSend {
        seat: seat.to_string(),
        text: prompt.to_owned(),
        route: None,
        effort: None,
        max_output_tokens: None,
    };
    let submitted = Box::pin(send(
        runtime,
        project,
        artifact_root,
        &command,
        cancellation,
    ))
    .await?;
    let run = parse_id::<RunId>(
        submitted["run"]
            .as_str()
            .ok_or_else(|| CliError("pipe run did not return a run ID".into()))?,
        "run",
    )?;
    let (answer, assistant_messages, _) =
        transcript::pipe_assistant_transcript(runtime, project, run).await?;
    let after_usage = pipe_seat_usage(runtime, project, seat).await?;
    let usage = usage_delta(&before_usage, &after_usage);
    let provider_usage = runtime
        .provider_usage_snapshot()?
        .into_iter()
        .map(|snapshot| {
            json!({
                "provider_id": snapshot.provider_id.as_str(),
                "provider_name": snapshot.provider_name,
                "route_id": snapshot.route_id.as_str(),
                "plan_name": snapshot.plan_name,
                "windows": snapshot.windows.into_iter().map(|window| json!({
                    "label": window.label,
                    "used_fraction": window.used_fraction,
                    "resets_at_unix_seconds": window.resets_at_unix_seconds,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let mut events = vec![json!({"type": "turn.started", "run": run})];
    events.extend(assistant_messages);
    events.push(json!({
        "type": "turn.completed",
        "run": run,
        "usage": usage["tokens"],
        "cost_microusd": usage["cost_microusd"],
        "provider_usage": provider_usage,
    }));
    Ok(json!({"run": run, "answer": answer, "usage": usage, "events": events}))
}

/// Process-wide guard for the one-shot `hull -p` command.
pub struct PipeRunLock(File);

impl PipeRunLock {
    /// Acquires the lock before the Store is opened.
    ///
    /// # Errors
    /// Returns a friendly contention error when another `hull -p` process owns the lock.
    pub fn acquire(data_dir: &Path) -> Result<Self, CliError> {
        let _data_root_guard = hull_runtime::prepare_data_root(data_dir)
            .map_err(|_| super::runtime_setup::data_directory_creation_error())?;
        let path = data_dir.join("pipe-run.lock");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options
            .open(&path)
            .map_err(|error| CliError(format!("open pipe-mode lock: {error}")))?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            let metadata = file
                .metadata()
                .map_err(|error| CliError(format!("inspect pipe-mode lock: {error}")))?;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(CliError("pipe-mode lock is a reparse point".into()));
            }
        }
        // The OS releases this exclusive lock when the file handle closes, including on process exit.
        // Keeping the lock file avoids stale lock files after a forced termination.
        match FileExt::try_lock(&file) {
            Ok(()) => {}
            Err(fs4::TryLockError::WouldBlock) => {
                return Err(CliError(
                    "another hull -p command is already running".into(),
                ));
            }
            Err(fs4::TryLockError::Error(error)) => {
                return Err(CliError(format!("lock pipe-mode run: {error}")));
            }
        }
        Ok(Self(file))
    }
}

impl Drop for PipeRunLock {
    fn drop(&mut self) {
        if let Err(error) = FileExt::unlock(&self.0) {
            tracing::warn!(%error, "could not unlock pipe-mode run");
        }
    }
}

async fn pipe_seat_usage(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
) -> Result<UsageTotals, CliError> {
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    snapshot
        .seats
        .iter()
        .find(|row| row.seat == seat)
        .map(|row| row.usage)
        .ok_or_else(|| CliError("pipe seat is missing from the project roster".into()))
}

/// What one pipe run added to the seat's totals. The cost is null unless every response in the
/// run had a catalog price.
pub(super) fn usage_delta(before: &UsageTotals, after: &UsageTotals) -> Value {
    let responses = after.responses.saturating_sub(before.responses);
    let priced = after
        .priced_responses
        .saturating_sub(before.priced_responses);
    json!({
        "tokens": {
            "input": after.input_tokens.saturating_sub(before.input_tokens),
            "output": after.output_tokens.saturating_sub(before.output_tokens),
            "cache_read": after.cache_read_tokens.saturating_sub(before.cache_read_tokens),
            "cache_write": after.cache_write_tokens.saturating_sub(before.cache_write_tokens),
        },
        "cost_microusd": (responses > 0 && priced == responses)
            .then(|| after.cost_microusd.saturating_sub(before.cost_microusd)),
    })
}

/// Resolves a prompt argument and optional piped context into the provider input.
///
/// # Errors
/// Returns an error when both sources are empty.
pub fn resolve_pipe_input(prompt: Option<&str>, stdin: &str) -> Result<String, CliError> {
    let stdin = stdin.trim();
    match (
        prompt.map(str::trim).filter(|value| !value.is_empty()),
        stdin.is_empty(),
    ) {
        (Some(prompt), false) => Ok(format!("Context from stdin:\n{stdin}\n\n{prompt}")),
        (Some(prompt), true) => Ok(prompt.to_owned()),
        (None, false) => Ok(stdin.to_owned()),
        (None, true) => Err(CliError(
            "pipe mode needs a non-empty prompt or stdin input".into(),
        )),
    }
}

/// Formats one event as a JSONL stream record.
///
/// # Errors
/// Returns an error when the event cannot be serialized as JSON.
pub fn render_stream_event(event: &Value) -> Result<String, CliError> {
    serde_json::to_string(event).map_err(|error| json_error(&error))
}

pub(super) async fn process_foreground_tick(
    runtime: &Runtime,
    project: ProjectId,
    host_routes: &hull_runtime::HostProviderRoutes,
) -> Result<bool, CliError> {
    let now = hull_core::Timestamp::now();
    let mut after = None;
    let mut had_foreground_activity = false;
    loop {
        let page = runtime
            .pending_wakes_due_page(project, now, after, hull_runtime::MAX_DUE_WAKE_PAGE_SIZE)
            .await?;
        had_foreground_activity |= !page.wakes.is_empty();
        dispatch_due_foreground_wakes(runtime, project, host_routes, page.wakes).await?;
        after = page.next_cursor;
        if after.is_none() {
            break;
        }
    }
    Ok(had_foreground_activity)
}

async fn dispatch_due_foreground_wakes(
    runtime: &Runtime,
    project: ProjectId,
    host_routes: &hull_runtime::HostProviderRoutes,
    due_wakes: Vec<hull_runtime::WakeIntent>,
) -> Result<(), CliError> {
    for wake in due_wakes {
        if let Err(error) = runtime
            .dispatch_wake(hull_runtime::WakeDispatchInput {
                project: Some(project),
                wake,
                route: host_routes.default_route.clone(),
                effort: None,
                max_output_tokens: None,
            })
            .await
        {
            if error.is_revision_conflict()
                || matches!(
                    error.store_error_kind(),
                    Some(
                        hull_runtime::RuntimeStoreErrorKind::WakeNotEligible
                            | hull_runtime::RuntimeStoreErrorKind::OwnerBusy
                    )
                )
            {
                // Another admission may have consumed the wake, or the target may still have
                // an active owner. Leave it pending for the next foreground scan.
                tracing::debug!(%error, "wake dispatch raced with a concurrent admission");
                continue;
            }
            return Err(error.into());
        }
    }
    Ok(())
}

/// Runs the Runtime headlessly and shuts down on interrupt or after the configured idle timeout.
/// A zero idle timeout leaves idle shutdown disabled.
///
/// # Errors
/// Returns an error when Runtime startup, foreground wake dispatch, or shutdown fails.
pub async fn run_foreground(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    idle_after_seconds: Option<u64>,
) -> Result<(), CliError> {
    let host_routes = super::load_host_routes(data_dir).await?;
    runtime.start_routine_scheduler(None)?;
    let idle_timeout = idle_after_seconds
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs);
    let mut idle_since = tokio::time::Instant::now();
    let run_result = loop {
        let idle_remaining =
            idle_timeout.map(|timeout| timeout.saturating_sub(idle_since.elapsed()));
        let keep_running = match idle_remaining {
            Some(remaining) => {
                wait_for_foreground_tick_or_idle_or_shutdown(tokio::signal::ctrl_c(), remaining)
                    .await
            }
            None => wait_for_foreground_tick_or_shutdown(tokio::signal::ctrl_c()).await,
        };
        match keep_running {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(error) => break Err(error),
        }
        match process_foreground_tick(runtime, project, &host_routes).await {
            Ok(true) => idle_since = tokio::time::Instant::now(),
            Ok(false) => {}
            Err(error) => break Err(error),
        }
    };
    let shutdown = runtime.shutdown(ShutdownMode::Drain).await;
    run_result?;
    shutdown?;
    Ok(())
}

/// Serializes command output as JSON or a readable pretty-printed value.
///
/// # Errors
/// Returns an error when serialization fails.
pub fn render_output(value: &Value, json_output: bool) -> Result<String, CliError> {
    if json_output {
        serde_json::to_string(value).map_err(|error| json_error(&error))
    } else if matches!(
        value["operation"].as_str(),
        Some("help" | "init_preview" | "seat_usage")
    ) {
        Ok(value["answer"].as_str().unwrap_or_default().to_owned())
    } else {
        serde_json::to_string_pretty(value).map_err(|error| json_error(&error))
    }
}
