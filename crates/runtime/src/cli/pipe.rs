//! One-shot CLI pipe execution, foreground lifecycle, and output formatting.

use super::{
    CliError, CommandId, ContentHash, Path, ProjectId, ProjectRelativePath, ROSTER_LIMIT, RunId,
    Runtime, STARTUP_LIMIT, SeatId, ShutdownMode, SourceRevision, Timestamp, json_error, parse_id,
    provider_usage_events, send, transcript,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    future::Future,
    io,
    os::fd::AsRawFd,
    time::Duration,
};

pub(super) fn wake_is_in_retry_backoff(
    wake_retry_after: &HashMap<crate::WakeId, tokio::time::Instant>,
    wake: crate::WakeId,
    now: tokio::time::Instant,
) -> bool {
    wake_retry_after
        .get(&wake)
        .is_some_and(|retry_after| *retry_after > now)
}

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
) -> Result<Value, CliError> {
    if super::is_init_request(prompt) {
        return super::init::dispatch(runtime, project, None, prompt).await;
    }
    if super::is_help_request(prompt) {
        return super::help::dispatch(runtime, project, None, prompt).await;
    }
    runtime
        .reconcile_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
        .await?;
    let data_dir = data_dir.to_path_buf();
    let route_config = runtime
        .blocking_call(move || Ok(crate::load_host_provider_routes(&data_dir)))
        .await?
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?;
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
    if !summary.has_credential_metadata {
        return Err(CliError(format!(
            "Sign in to {} to start work.",
            summary.provider_name
        )));
    }
    if route_config.route_source.is_none() {
        return Err(CliError(
            "send needs a default route source in provider-routes.json or --source FILE".into(),
        ));
    }
    let receipt = runtime
        .ensure_native_seat_for_start(crate::EnsureNativeSeatForStart {
            request_id: CommandId::new(),
            project,
            candidate_seat: SeatId::new(),
            explicitly_selected_seat: None,
        })
        .await?;
    let seat = receipt.seat;
    let before_usage = pipe_seat_usage(runtime, project, seat).await?;
    let submitted = Box::pin(send(
        runtime,
        project,
        artifact_root,
        &seat.to_string(),
        prompt,
        None,
        None,
        None,
        None,
        false,
    ))
    .await?;
    if submitted["held"] == true {
        return Err(CliError(
            "the Hull CLI seat is under human control; hand it back before using pipe mode".into(),
        ));
    }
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
    let provider_usage = provider_usage_events(runtime.provider_usage_snapshot()?);
    let mut events = vec![json!({"type": "turn.started", "run": run})];
    events.extend(assistant_messages);
    events.push(json!({
        "type": "turn.completed",
        "run": run,
        "usage": usage["tokens"],
        "cost": usage["costs"],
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
        fs::create_dir_all(data_dir)
            .map_err(|error| CliError(format!("create data directory: {error}")))?;
        let path = data_dir.join("pipe-run.lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| CliError(format!("open pipe-mode lock: {error}")))?;
        // flock is released by the kernel if the process exits or is killed.
        // Keeping the lock file avoids stale lock files after SIGKILL.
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
        Ok(Self(file))
    }
}

impl Drop for PipeRunLock {
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

async fn pipe_seat_usage(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
) -> Result<Value, CliError> {
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let row = snapshot
        .seats
        .iter()
        .find(|row| row.seat == seat)
        .ok_or_else(|| CliError("pipe seat is missing from the project roster".into()))?;
    serde_json::to_value(&row.usage).map_err(json_error)
}

pub(super) fn usage_delta(before: &Value, after: &Value) -> Value {
    let before_usage = &before["value"];
    let after_usage = &after["value"];
    if before["availability"] != "available" || after["availability"] != "available" {
        return json!({
            "status": null,
            "token_coverage": null,
            "tokens": null,
            "cost_coverage": null,
            "costs": [],
        });
    }
    let before_tokens = &before_usage["tokens"];
    let after_tokens = &after_usage["tokens"];
    let token_fields = ["input", "output", "cache_read", "cache_write"];
    let tokens = if after_tokens.is_object() {
        let mut delta = serde_json::Map::new();
        for field in token_fields {
            if let (Some(value), Some(previous)) =
                (after_tokens[field].as_u64(), before_tokens[field].as_u64())
            {
                delta.insert(field.into(), json!(value.saturating_sub(previous)));
            }
        }
        Value::Object(delta)
    } else {
        Value::Null
    };
    let before_costs = before_usage["costs"].as_array();
    let costs = after_usage["costs"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let currency = item["currency"].clone();
                    let previous = before_costs
                        .and_then(|items| items.iter().find(|old| old["currency"] == currency))
                        .and_then(|old| old["micros"].as_u64())
                        .unwrap_or_default();
                    json!({
                        "currency": currency,
                        "micros": item["micros"].as_u64().unwrap_or_default().saturating_sub(previous),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({
        "status": after_usage["status"],
        "token_coverage": after_usage["token_coverage"],
        "tokens": tokens,
        "cost_coverage": after_usage["cost_coverage"],
        "costs": costs,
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
    serde_json::to_string(event).map_err(json_error)
}

async fn load_foreground_host_routes(
    runtime: &Runtime,
    data_dir: &Path,
) -> Result<crate::HostProviderRoutes, CliError> {
    let data_dir = data_dir.to_path_buf();
    runtime
        .blocking_call(move || Ok(crate::load_host_provider_routes(&data_dir)))
        .await?
        .map_err(|error| CliError(format!("load host provider routes: {error}")))
}

pub(super) async fn process_foreground_tick(
    runtime: &Runtime,
    project: ProjectId,
    host_routes: &crate::HostProviderRoutes,
    holder: &str,
    source_revision: &SourceRevision,
    idle_policy: crate::lifecycle::IdlePolicy,
    wake_retry_after: &mut HashMap<crate::WakeId, tokio::time::Instant>,
) -> Result<bool, CliError> {
    let now = runtime.scheduler_now()?;
    let mut after = None;
    let mut had_foreground_activity = false;
    loop {
        let page = runtime
            .pending_wakes_due_page(project, now, after, hull_store::MAX_DUE_WAKE_PAGE_SIZE)
            .await?;
        had_foreground_activity |= !page.wakes.is_empty();
        dispatch_due_foreground_wakes(
            runtime,
            project,
            host_routes,
            holder,
            now,
            page.wakes,
            wake_retry_after,
        )
        .await?;
        after = page.next_cursor;
        if after.is_none() {
            break;
        }
    }
    if idle_policy.enabled {
        let seats = runtime
            .seat_lifecycle_records(project, STARTUP_LIMIT)
            .await?;
        reconcile_foreground_idle_seats(
            runtime,
            project,
            holder,
            source_revision,
            now,
            idle_policy,
            seats,
        )
        .await;
    }
    Ok(had_foreground_activity)
}

async fn dispatch_due_foreground_wakes(
    runtime: &Runtime,
    project: ProjectId,
    host_routes: &crate::HostProviderRoutes,
    holder: &str,
    now: Timestamp,
    due_wakes: Vec<hull_store::WakeIntent>,
    wake_retry_after: &mut HashMap<crate::WakeId, tokio::time::Instant>,
) -> Result<(), CliError> {
    let retry_check = tokio::time::Instant::now();
    wake_retry_after.retain(|_, retry_after| *retry_after > retry_check);
    for wake in due_wakes {
        let wake_id = wake.id;
        let retry_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        if wake_is_in_retry_backoff(wake_retry_after, wake_id, tokio::time::Instant::now()) {
            continue;
        }
        wake_retry_after.remove(&wake_id);
        let expires_at = Timestamp::from_utc(
            now.as_utc() + chrono::Duration::seconds(crate::OWNER_LEASE_SECONDS),
        );
        if let Err(error) = runtime
            .dispatch_wake(crate::WakeDispatchInput {
                project,
                wake,
                claim_command_id: CommandId::new(),
                generate_command_id: CommandId::new(),
                holder: holder.to_owned(),
                now,
                expires_at,
                route: host_routes.default_route.clone(),
                route_source: host_routes.route_source.clone(),
                effort: None,
                max_output_tokens: None,
            })
            .await
        {
            if error.is_revision_conflict()
                || matches!(
                    &error,
                    crate::RuntimeError::Store(hull_store::StoreError::WakeAlreadyClaimed)
                )
            {
                // Selection conflicts can leave the durable wake claimed. Cool down only this
                // wake while servicing other work; the pending wake is retried after claim expiry.
                tracing::debug!(%error, "wake dispatch will be retried after claim recovery");
                wake_retry_after.insert(wake_id, retry_deadline);
                continue;
            }
            return Err(error.into());
        }
    }
    Ok(())
}

async fn reconcile_foreground_idle_seats(
    runtime: &Runtime,
    project: ProjectId,
    holder: &str,
    source_revision: &SourceRevision,
    now: Timestamp,
    idle_policy: crate::lifecycle::IdlePolicy,
    seats: Vec<hull_store::SeatLifecycleRecord>,
) {
    for seat in seats {
        let expires = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(30));
        let Ok(lease) = runtime
            .acquire_owner(project, seat.seat, holder.to_owned(), expires)
            .await
        else {
            continue;
        };
        let _decision = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat.seat,
                lease.fence,
                source_revision.clone(),
                now,
                Some(seat.last_activity_utc),
                idle_policy,
                STARTUP_LIMIT,
            )
            .await;
        // This lease only fences the idle-state check. Retaining it while the seat stays awake
        // blocks a scheduled wake from acquiring ownership on a later foreground tick.
        let _ = runtime
            .release_owner(project, lease.fence, holder.to_owned())
            .await;
    }
}

/// Runs the Runtime headlessly and shuts down on interrupt or after the configured idle timeout.
/// A zero idle timeout leaves idle shutdown disabled.
///
/// # Errors
/// Returns an error when Runtime startup, lifecycle reconciliation, or shutdown fails.
pub async fn run_foreground(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    idle_after_seconds: Option<u64>,
) -> Result<(), CliError> {
    let host_routes = load_foreground_host_routes(runtime, data_dir).await?;
    runtime.reconcile_startup(project, STARTUP_LIMIT).await?;
    runtime.start_routine_scheduler()?;
    let holder = format!("hull-cli-{}", std::process::id());
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("hull-cli/lifecycle")
            .map_err(|error| CliError(error.to_string()))?,
        ContentHash::sha256(b"hull-cli-lifecycle-v1"),
    );
    let idle_policy = crate::lifecycle::IdlePolicy {
        enabled: idle_after_seconds.is_some_and(|seconds| seconds > 0),
        idle_after: chrono::Duration::seconds(
            i64::try_from(idle_after_seconds.unwrap_or_default()).unwrap_or(i64::MAX),
        ),
    };
    let mut wake_retry_after = HashMap::new();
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
        match process_foreground_tick(
            runtime,
            project,
            &host_routes,
            &holder,
            &source_revision,
            idle_policy,
            &mut wake_retry_after,
        )
        .await
        {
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
        serde_json::to_string(value).map_err(json_error)
    } else if matches!(
        value["operation"].as_str(),
        Some("help" | "init_preview" | "seat_usage")
    ) {
        Ok(value["answer"].as_str().unwrap_or_default().to_owned())
    } else {
        serde_json::to_string_pretty(value).map_err(json_error)
    }
}
