//! Seat-send requests and slash-command message expansion for the CLI.

use super::{
    CliError, Message, MessageId, Path, PathBuf, ProjectId, ProviderEffort,
    ProviderRequestDefaults, ROSTER_LIMIT, Role, RunId, Runtime, Scope, SeatId, SeatModelRoute,
    TaskId, parse_id,
};
use serde_json::{Value, json};
use std::env;

pub(super) async fn send(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    command: &super::CliCommand,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<Value, CliError> {
    let super::CliCommand::SeatSend {
        seat: seat_id,
        text,
        route,
        effort,
        max_output_tokens,
    } = command
    else {
        return Err(CliError("expected a seat-send command".into()));
    };
    if text.trim().is_empty() {
        return Err(CliError(
            "seat message must not be empty; no task was created".into(),
        ));
    }
    if super::is_init_request(text) {
        let seat = parse_id::<SeatId>(seat_id, "seat")?;
        return super::init::dispatch(runtime, project, Some(seat), text).await;
    }
    if super::is_help_request(text) {
        let seat = parse_id::<SeatId>(seat_id, "seat")?;
        return super::help::dispatch(runtime, project, Some(seat), text).await;
    }
    // Keep malformed /model forms on this path so they report selection errors instead of reaching
    // generation.
    if text
        .trim_start()
        .strip_prefix("/model")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return select_model(runtime, project, seat_id, text).await;
    }
    let clear = hull_runtime::commands::parse_clear_command(text)
        .map_err(|error| CliError(error.to_string()))?;
    let compact = hull_runtime::commands::parse_compact_command(text);
    let request = SeatTurnRequest {
        seat: parse_id::<SeatId>(seat_id, "seat")?,
        text,
        route: route.as_deref(),
        effort: effort.clone(),
        max_output_tokens: *max_output_tokens,
    };
    if clear {
        runtime
            .clear_transcript_context(Some(project), request.seat)
            .await?;
        return Ok(json!({ "seat": request.seat, "cleared": true }));
    }
    if let Some(compact) = compact {
        return compact_seat(runtime, project, artifact_root, &request, compact).await;
    }
    let steer_busy = steers_busy_messages(data_dir(artifact_root)?);
    let turn = send_message(runtime, project, &request, steer_busy, cancellation).await?;
    Ok(match turn.run {
        Some(run) => {
            json!({ "seat": turn.seat, "task": turn.task, "run": run, "completed": true })
        }
        None => json!({
            "seat": turn.seat,
            "task": turn.task,
            "steered": true,
            "completed": false,
            "message": "The busy seat read the message in its running turn, which is still going.",
        }),
    })
}

/// The app's setting for a message sent to a busy seat, on unless the user turned it off.
fn steers_busy_messages(data_dir: &Path) -> bool {
    app_preference(data_dir, "steer_busy_messages") != Some(Value::Bool(false))
}

/// One value from the app's preferences file, read each time so a change in Settings applies at
/// once.
pub(super) fn app_preference(data_dir: &Path, key: &str) -> Option<Value> {
    let bytes = std::fs::read(data_dir.join("preferences.json")).ok()?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()?
        .get(key)
        .cloned()
}

/// A message for one seat, with optional route and request-limit overrides.
pub(super) struct SeatTurnRequest<'a> {
    pub(super) seat: SeatId,
    pub(super) text: &'a str,
    pub(super) route: Option<&'a str>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) max_output_tokens: Option<u32>,
}

/// Where a seat message went.
pub(super) struct SentTurn {
    pub(super) seat: SeatId,
    pub(super) task: TaskId,
    /// The message's own run, or `None` when the seat's running turn read it.
    pub(super) run: Option<RunId>,
}

async fn require_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) -> Result<(), CliError> {
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    snapshot
        .seats
        .iter()
        .any(|row| row.seat == seat)
        .then_some(())
        .ok_or_else(|| CliError("seat was not found in this project".into()))
}

fn data_dir(artifact_root: &Path) -> Result<&Path, CliError> {
    artifact_root
        .parent()
        .ok_or_else(|| CliError("artifact directory has no data directory".into()))
}

/// Starts a task for the message on the seat and returns after its run finishes. A busy seat
/// gets it the way the app sends it: into the running turn when `steer_busy`, else in a turn of
/// its own.
pub(super) async fn send_message(
    runtime: &Runtime,
    project: ProjectId,
    request: &SeatTurnRequest<'_>,
    steer_busy: bool,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<SentTurn, CliError> {
    let SeatTurnRequest {
        seat,
        text,
        route,
        effort,
        max_output_tokens,
    } = request;
    let (seat, text) = (*seat, *text);
    let message = message_for_send(runtime, project, text).await?;
    require_seat(runtime, project, seat).await?;
    if runtime.seat_is_busy((Some(project), seat))? {
        if route.is_some() || effort.is_some() || max_output_tokens.is_some() {
            return Err(CliError(
                "the seat is busy, so --route, --effort and --max-output-tokens cannot apply; send the message without them or wait for the seat to finish. No task was created".into(),
            ));
        }
        let current = runtime
            .seat_view(project, seat)
            .await?
            .current_task
            .map_err(|error| CliError(format!("could not read the seat's task: {error:?}")))?;
        // A task made here needs a turn of its own: the running turn would read the message and
        // leave the task with nothing to run it.
        let (scope, task, steer_busy) =
            if let Some(hull_core::SeatTaskSummary { id: task, .. }) = current {
                let work = runtime.work_snapshot(project, task, 1).await?;
                (work.scope, task, steer_busy)
            } else {
                if !matches!(
                    runtime
                        .seat_model_selection(project, seat)
                        .await?
                        .current_route,
                    hull_runtime::SeatModelRouteStatus::Configured { .. }
                ) {
                    return Err(CliError(
                        "the seat's selected route is unavailable; no task was created".into(),
                    ));
                }
                let (scope, task) = create_task(runtime, project, seat, text, &message).await?;
                (scope, task, false)
            };
        return queue_message(
            runtime,
            seat,
            (scope, task),
            message,
            steer_busy,
            cancellation,
        )
        .await;
    }
    let route = if let Some(route) = route {
        let route = hull_runtime::RouteId::from(*route);
        if !runtime
            .is_route_registered(&route)
            .map_err(|error| CliError(format!("route preflight failed: {error}")))?
        {
            return Err(CliError(format!(
                "route {} is unavailable; no task was created",
                route.as_str()
            )));
        }
        Some(route)
    } else {
        let selection = runtime.seat_model_selection(project, seat).await?;
        if !matches!(
            selection.current_route,
            hull_runtime::SeatModelRouteStatus::Configured { .. }
        ) {
            return Err(CliError(
                "the seat's selected route is unavailable; no task was created".into(),
            ));
        }
        None
    };
    let (scope, task) = create_task(runtime, project, seat, text, &message).await?;
    let run = RunId::new();
    let progress = skill_install_progress(runtime, run)?;
    let generation = runtime.run_work_turn(hull_runtime::WorkTurn {
        run,
        work: (scope, task),
        owner: seat,
        message: message.clone(),
        route,
        effort: effort.clone(),
        max_output_tokens: *max_output_tokens,
    });
    tokio::pin!(generation);
    // A cancelled caller stops this run only; keep polling so the run can finish its cancellation.
    let result = tokio::select! {
        result = &mut generation => result,
        () = stop_run_when_cancelled(runtime, run, cancellation) => generation.await,
    };
    progress.abort();
    match result {
        Ok(()) => Ok(SentTurn {
            seat,
            task,
            run: Some(run),
        }),
        // Another turn took the seat after the check above, so the new task waits for it.
        Err(error)
            if error.store_error_kind() == Some(hull_runtime::RuntimeStoreErrorKind::OwnerBusy) =>
        {
            queue_message(runtime, seat, (scope, task), message, false, cancellation).await
        }
        Err(error) => Err(generation_cli_error(error, task, seat)),
    }
}

async fn create_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    text: &str,
    message: &Message,
) -> Result<(Scope, TaskId), CliError> {
    let task = TaskId::new();
    let title = text
        .lines()
        .next()
        .unwrap_or("CLI request")
        .chars()
        .take(160)
        .collect();
    let scope = Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?;
    runtime
        .create_task_with_input(project, task, title, seat, vec![message.clone()])
        .await
        .map_err(|error| CliError(format!("could not create task {task}: {error}")))?;
    Ok((scope, task))
}

/// Hands a message for a busy seat to the queue the app uses, and waits until it is read.
async fn queue_message(
    runtime: &Runtime,
    seat: SeatId,
    (scope, task): (Scope, TaskId),
    message: Message,
    steer_busy: bool,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<SentTurn, CliError> {
    let hull_runtime::SeatModelRouteStatus::Configured { route_id, .. } = runtime
        .seat_model_selection(scope.project(), seat)
        .await?
        .current_route
    else {
        return Err(CliError(
            "the seat's selected route is unavailable; the message was not sent".into(),
        ));
    };
    let run = RunId::new();
    let delivery = runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat,
                message,
                execution: hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((scope, task)),
                    route: route_id,
                    max_output_tokens: None,
                },
                steer_busy,
            },
            cancellation.clone(),
        )
        .await?;
    let run = match delivery.wait_for_completion().await {
        Ok(()) => Some(run),
        Err(hull_runtime::RuntimeError::RunSteered) => None,
        Err(error) => {
            return Err(CliError(format!(
                "the message to the busy seat did not complete: {error}"
            )));
        }
    };
    Ok(SentTurn { seat, task, run })
}

async fn request_defaults(
    data_dir: &Path,
    route: &hull_runtime::RouteId,
) -> Result<ProviderRequestDefaults, CliError> {
    let config = super::load_host_routes(data_dir).await?;
    Ok(config
        .request_defaults
        .iter()
        .find(|(configured, _)| configured == route)
        .map(|(_, defaults)| defaults.clone())
        .unwrap_or_default())
}

async fn compact_seat(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    request: &SeatTurnRequest<'_>,
    compact: hull_runtime::commands::CompactCommand,
) -> Result<Value, CliError> {
    let seat = request.seat;
    require_seat(runtime, project, seat).await?;
    let route = if let Some(route) = request.route {
        hull_runtime::RouteId::from(route)
    } else {
        let selection = runtime.seat_model_selection(project, seat).await?;
        match selection.current_route {
            hull_runtime::SeatModelRouteStatus::Configured { route_id, .. } => route_id,
            hull_runtime::SeatModelRouteStatus::Unavailable { .. } => {
                let missing_host_default = selection
                    .route_settings
                    .as_ref()
                    .and_then(|settings| settings.default_route.as_ref())
                    .is_none()
                    && selection.selection.current.is_none();
                return Err(CliError(
                    if missing_host_default {
                        "compact needs a default route in provider-routes.json or --route ID"
                    } else {
                        "the seat's selected route is unavailable; no compaction was started"
                    }
                    .into(),
                ));
            }
        }
    };
    let defaults = request_defaults(data_dir(artifact_root)?, &route).await?;
    super::compact::dispatch(
        runtime,
        hull_runtime::CompactContextInput {
            project: Some(project),
            seat,
            route,
            what_to_keep: compact.what_to_keep,
            effort: request.effort.clone().or(defaults.effort),
            max_output_tokens: request.max_output_tokens.or(defaults.max_output_tokens),
            cancellation: tokio_util::sync::CancellationToken::new(),
        },
    )
    .await
}

async fn stop_run_when_cancelled(
    runtime: &Runtime,
    run: RunId,
    cancellation: &tokio_util::sync::CancellationToken,
) {
    cancellation.cancelled().await;
    // Admission may still be in flight, so retry until the run is active and stops.
    while runtime.cancel(run).await.is_err() {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

pub(super) fn skill_install_progress(
    runtime: &Runtime,
    run: RunId,
) -> Result<tokio::task::JoinHandle<()>, CliError> {
    let mut activity = runtime.prepare_tool_activity(run)?;
    Ok(tokio::spawn(async move {
        while activity.receiver_mut().changed().await.is_ok() {
            if let Some(description) = activity.snapshot().description
                && description.starts_with("Installing skill to ")
            {
                eprintln!("{description}");
            }
        }
    }))
}

async fn select_model(
    runtime: &Runtime,
    project: ProjectId,
    seat_id: &str,
    text: &str,
) -> Result<Value, CliError> {
    let mut arguments = text.split_whitespace();
    let _command = arguments.next();
    let Some(route_id) = arguments.next() else {
        return Err(CliError("/model needs one configured route ID".into()));
    };
    if arguments.next().is_some() {
        return Err(CliError(
            "/model takes exactly one configured route ID".into(),
        ));
    }

    let seat = parse_id::<SeatId>(seat_id, "seat")?;
    let target = SeatModelRoute::new(route_id).map_err(|error| {
        CliError(format!(
            "invalid configured route ID: {error}; no model change was made"
        ))
    })?;

    let updated_selection = runtime
        .request_seat_model_change(project, seat, target)
        .await
        .map_err(|error| match error {
            hull_runtime::RuntimeError::SeatModelRouteUnavailable => CliError(format!(
                "configured route {route_id} was not found or is unavailable; no model change was made"
            )),
            error => CliError(format!("model change failed: {error}")),
        })?;

    Ok(json!({
        "seat": seat,
        "route_id": route_id,
        "message": "Model selection saved for the next turn.",
        "selection": updated_selection,
    }))
}

fn generation_cli_error(error: hull_runtime::RuntimeError, task: TaskId, seat: SeatId) -> CliError {
    match error {
        hull_runtime::RuntimeError::Provider(ref error) if error.is_local_credential_failure() => {
            CliError(format!(
                "task {task} was created with the full request saved, but Hull could not access the provider credential. Check the provider connection before trying again."
            ))
        }
        hull_runtime::RuntimeError::SeatModelRouteUnavailable => CliError(format!(
            "task {task} was created with the full request saved. Its route changed or became unavailable before generation admission, so no provider request was sent. Correct the route, then resubmit the message with `seat {seat} send`."
        )),
        hull_runtime::RuntimeError::ProviderRoutePreflight(
            hull_runtime::ProviderError::MissingOAuthProfile,
        ) => CliError(format!(
            "task {task} was created with the full request saved, but there is no saved sign-in profile for this OAuth route. No provider request was sent. Sign in with `hull auth login`, then resubmit the message with `seat {seat} send`."
        )),
        error => CliError(format!(
            "task {task} was created with the full request saved, but execution failed: {error}"
        )),
    }
}

pub(super) async fn message_for_send(
    runtime: &Runtime,
    project: ProjectId,
    text: &str,
) -> Result<Message, CliError> {
    let trimmed_text = text.trim_start();
    if !trimmed_text.starts_with('/') {
        return Ok(Message::from_text(Role::User, text.to_owned()));
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    let registry = runtime.command_registry(project, home.as_deref()).await?;
    let entry = registry.matching_entry(text);
    let name = entry.map(|entry| entry.name.clone()).or_else(|| {
        trimmed_text
            .strip_prefix('/')
            .and_then(|command| command.split_whitespace().next())
            .map(str::to_owned)
    });
    let original = text.to_owned();
    let (registry, result) = tokio::task::spawn_blocking(move || {
        let result = registry.expand_message(&original);
        (registry, result)
    })
    .await
    .map_err(|_| CliError("command expansion worker failed".to_owned()))?;
    let entry = registry.matching_entry(text);
    if !matches!(
        result,
        Ok(None)
            | Err(hull_runtime::commands::CommandError::InvalidArguments
                | hull_runtime::commands::CommandError::BuiltIn)
    ) && let Some(name) = &name
        && entry.is_none_or(|entry| entry.source.is_some())
        && let Some(diagnostic) = matching_command_diagnostic(
            &registry,
            name,
            entry.and_then(|entry| entry.source.as_deref()),
        )
    {
        return Err(command_diagnostic_error(name, diagnostic));
    }
    let expanded = result.map_err(|error| match error {
        hull_runtime::commands::CommandError::BuiltIn => CliError(format!(
            "built-in command /{} is not supported by seat send; use /help for available CLI operations",
            name.as_deref().unwrap_or_default()
        )),
        hull_runtime::commands::CommandError::MissingArgument(index) => CliError(format!(
            "command /{} is missing required positional argument ${index}; supply values through ${index} after the command",
            name.as_deref().unwrap_or_default()
        )),
        error => CliError(error.to_string()),
    })?;
    // A skill stays as typed; the model loads it through the skill tool.
    Ok(expanded.map_or_else(
        || Message::from_text(Role::User, text.to_owned()),
        |expanded| expanded.into_message(MessageId::new(), Vec::new()),
    ))
}

fn matching_command_diagnostic<'a>(
    registry: &'a hull_runtime::commands::CommandRegistry,
    name: &str,
    source: Option<&Path>,
) -> Option<&'a hull_runtime::commands::CommandDiagnostic> {
    registry.diagnostics().iter().find(|diagnostic| {
        diagnostic.kind == hull_runtime::commands::CommandDiagnosticKind::Definition
            && diagnostic
                .source
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|directory| directory == "commands")
            && diagnostic
                .source
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.eq_ignore_ascii_case(name))
            && source.is_none_or(|source| diagnostic.source.as_path() == source)
    })
}

fn command_diagnostic_error(
    name: &str,
    diagnostic: &hull_runtime::commands::CommandDiagnostic,
) -> CliError {
    CliError(format!(
        "command /{name} is unavailable: {}: {}",
        diagnostic.source.display(),
        diagnostic.message
    ))
}
