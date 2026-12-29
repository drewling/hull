//! One-shot CLI pipe execution, foreground lifecycle, and output formatting.

use super::{
    CliError, Path, ProjectId, ROSTER_LIMIT, Runtime, SeatId, json_error,
    runtime_setup::shutdown_command_runtime,
    seat_send::{SeatTurnRequest, send_message},
    transcript,
};
use hull_core::UsageTotals;
use hull_runtime::RuntimeChange;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::{
    fs::{self, File},
    time::Duration,
};
use tokio::sync::broadcast::error::RecvError;

/// Runs one prompt to completion on the dedicated CLI seat and returns only transcript content.
///
/// # Errors
/// Returns an error when the seat, provider route, generation, or transcript cannot be read.
pub async fn run_pipe_prompt(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    prompt: &str,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<Value, CliError> {
    if super::is_init_request(prompt) {
        return super::init::dispatch(runtime, project, None, prompt).await;
    }
    if super::is_help_request(prompt) {
        return super::help::dispatch(runtime, project, None, prompt).await;
    }
    let settings = super::load_host_routes(data_dir).await?.settings();
    // Checked before the seat is made, so a Hull with nothing signed in gains no seat.
    if settings.first_usable_route().is_none() {
        return Err(CliError(settings.route_summaries.first().map_or_else(
            || {
                "No provider route is configured. Add one in Settings > Providers, then retry."
                    .into()
            },
            |route| format!("Sign in to {} to start work.", route.provider_name),
        )));
    }
    let seat = runtime
        .ensure_native_seat_for_start(hull_runtime::EnsureNativeSeatForStart {
            project,
            candidate_seat: SeatId::new(),
            explicitly_selected_seat: None,
        })
        .await?;
    // The pipe seat may have its own model, signed in or not.
    if let hull_runtime::SeatModelRouteStatus::Configured {
        route_id,
        provider_name,
        ..
    } = runtime
        .seat_model_selection(project, seat)
        .await?
        .current_route
        && settings
            .route_summaries
            .iter()
            .any(|route| route.id == route_id && !route.can_run())
    {
        return Err(CliError(format!(
            "Sign in to {provider_name} to start work."
        )));
    }
    let before_usage = pipe_seat_usage(runtime, project, seat).await?;
    let run = Box::pin(send_message(
        runtime,
        project,
        &SeatTurnRequest {
            seat,
            text: prompt,
            route: None,
            effort: None,
            max_output_tokens: None,
        },
        // A one-shot prompt needs a reply of its own.
        false,
        cancellation,
    ))
    .await?
    .run
    .ok_or_else(|| CliError("the prompt joined another turn and has no reply of its own".into()))?;
    let runs = runtime
        .wait_for_task_reply(project, run, cancellation)
        .await?;
    let (answer, assistant_messages, _) =
        transcript::pipe_assistant_transcript(runtime, project, &runs).await?;
    let after_usage = pipe_seat_usage(runtime, project, seat).await?;
    let usage = usage_delta(&before_usage, &after_usage);
    let mut events = vec![json!({"type": "turn.started", "run": run})];
    events.extend(assistant_messages);
    events.push(json!({
        "type": "turn.completed",
        "run": run,
        "usage": usage["tokens"],
        "cost_microusd": usage["cost_microusd"],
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
        super::runtime_setup::ensure_data_directory(data_dir)?;
        let path = data_dir.join("pipe-run.lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| CliError(format!("open pipe-mode lock: {error}")))?;
        lock_pipe_run(&file)?;
        Ok(Self(file))
    }
}

// The lock is released by the kernel if the handle closes or the process exits.
#[cfg(unix)]
fn lock_pipe_run(file: &File) -> Result<(), CliError> {
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == -1 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock {
            return Err(CliError(
                "another hull -p command is already running".into(),
            ));
        }
        return Err(CliError(format!("lock pipe-mode run: {error}")));
    }
    Ok(())
}

#[cfg(windows)]
fn lock_pipe_run(file: &File) -> Result<(), CliError> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(CliError(
            "another hull -p command is already running".into(),
        )),
        Err(std::fs::TryLockError::Error(error)) => {
            Err(CliError(format!("lock pipe-mode run: {error}")))
        }
    }
}

impl Drop for PipeRunLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        if unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) } == -1 {
            tracing::warn!(error = %std::io::Error::last_os_error(), "could not unlock pipe-mode run");
        }
        #[cfg(windows)]
        if let Err(error) = self.0.unlock() {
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

/// Runs the Runtime headlessly and shuts down on interrupt or after the configured idle timeout.
/// A zero idle timeout leaves idle shutdown disabled.
///
/// # Errors
/// Returns an error when Runtime startup, the interrupt wait or shutdown fails.
pub async fn run_foreground(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    idle_after_seconds: Option<u64>,
) -> Result<(), CliError> {
    runtime
        .register_host_project_context(data_dir, project)
        .await
        .map_err(|error| CliError(format!("open project context: {error}")))?;
    // Subscribed before the scheduler starts, so no run it starts goes unseen.
    let mut changes = runtime.subscribe_changes();
    runtime.start_routine_scheduler(None)?;
    let idle_timeout = idle_after_seconds
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs);
    let mut idle_since = tokio::time::Instant::now();
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    let run_result = loop {
        let deadline = idle_timeout.and_then(|timeout| idle_since.checked_add(timeout));
        let idle = async move {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            result = &mut interrupt => {
                break result.map_err(|error| CliError(format!("wait for interrupt: {error}")));
            }
            change = changes.recv() => {
                if matches!(change, Ok(RuntimeChange::Run(_)) | Err(RecvError::Lagged(_))) {
                    idle_since = tokio::time::Instant::now();
                }
            }
            () = idle => {
                if !runtime.has_outstanding_work() {
                    break Ok(());
                }
                idle_since = tokio::time::Instant::now();
            }
        }
    };
    let shutdown = shutdown_command_runtime(runtime).await;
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

#[cfg(all(test, windows))]
mod windows {
    use super::*;
    use hull_runtime::update::windows_transaction::prepare_private_data_root;

    #[test]
    fn pipe_lock_protects_a_fresh_profile_and_releases_on_drop() {
        let parent = tempfile::tempdir().unwrap();
        let profile = parent.path().join("new-profile");
        let lock = PipeRunLock::acquire(&profile).unwrap();
        prepare_private_data_root(&profile)
            .unwrap()
            .verify_private()
            .unwrap();

        let duplicate = PipeRunLock::acquire(&profile);
        assert!(matches!(duplicate, Err(error) if error.to_string().contains("already running")));

        drop(lock);
        PipeRunLock::acquire(&profile).unwrap();
    }
}
