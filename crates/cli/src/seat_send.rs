//! Seat-send requests and slash-command message expansion for the CLI.

use super::{
    CliError, ContentBlock, Message, MessageId, Path, PathBuf, ProjectId, ProviderEffort,
    ProviderRequestDefaults, ROSTER_LIMIT, Role, RunId, Runtime, Scope, SeatId, SeatModelRoute,
    SeatModelTarget, TaskId, parse_id,
};
use serde_json::{Value, json};
use std::env;

#[expect(
    clippy::too_many_lines,
    reason = "Slash-command handling and route preflight precede durable task creation and generation."
)]
pub(super) async fn send(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    command: &super::CliCommand,
) -> Result<Value, CliError> {
    let super::CliCommand::SeatSend {
        seat: seat_id,
        text,
        route,
        effort: effort_override,
        max_output_tokens: max_output_tokens_override,
    } = command
    else {
        return Err(CliError("expected a seat-send command".into()));
    };
    let route_id = route.as_deref();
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
    let message = if compact.is_none() && !clear {
        Some(message_for_send(runtime, project, text).await?)
    } else {
        None
    };
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
    if clear {
        runtime.clear_transcript_context(project, seat_id).await?;
        return Ok(json!({ "seat": seat_id, "cleared": true }));
    }
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    snapshot
        .seats
        .iter()
        .find(|seat| seat.seat == seat_id)
        .ok_or_else(|| CliError("seat was not found in this project".into()))?;
    let explicit_route_override = route_id.is_some();
    let operation_name = if compact.is_some() { "compact" } else { "send" };
    let route_config = if explicit_route_override || compact.is_some() {
        let data_dir = artifact_root
            .parent()
            .ok_or_else(|| CliError("artifact directory has no data directory".into()))?;
        Some(super::load_host_routes(data_dir).await?)
    } else {
        None
    };
    let configured_default = route_config
        .as_ref()
        .and_then(|config| config.default_route.as_ref())
        .map(|route| route.as_str().to_owned());
    let (selected_compaction_route, compaction_route_error) =
        if compact.is_some() && !explicit_route_override {
            let selection = runtime.seat_model_selection(project, seat_id).await?;
            let missing_host_default = selection
                .route_settings
                .as_ref()
                .and_then(|settings| settings.default_route.as_ref())
                .is_none()
                && matches!(&selection.selection.current, SeatModelTarget::HostDefault);
            let route_status =
                if selection.selection.pending.is_some() && !selection.selection.pending_failed {
                    selection.pending_route.as_ref()
                } else {
                    Some(&selection.current_route)
                };
            let selected_route = match route_status {
                Some(hull_runtime::SeatModelRouteStatus::Configured { route_id, .. }) => {
                    Some(route_id.as_str().to_owned())
                }
                Some(hull_runtime::SeatModelRouteStatus::Unavailable { .. }) | None => None,
            };
            let error = selected_route.is_none().then_some(if missing_host_default {
                "compact needs a default route in provider-routes.json or --route ID"
            } else {
                "the seat's selected route is unavailable; no compaction was started"
            });
            (selected_route, error)
        } else {
            (None, None)
        };
    let route_id = route_id
        .map(str::to_owned)
        .or(selected_compaction_route)
        .or_else(|| {
            (compact.is_none() && !explicit_route_override)
                .then(|| configured_default.clone())
                .flatten()
        })
        .or_else(|| {
            (compact.is_none() && !explicit_route_override).then_some("seat-model-selection".into())
        })
        .ok_or_else(|| {
            CliError(if compact.is_some() {
                compaction_route_error
                    .unwrap_or(
                        "the seat's selected route is unavailable; no compaction was started",
                    )
                    .into()
            } else {
                format!(
                    "{operation_name} needs a default route in provider-routes.json or --route ID"
                )
            })
        })?;
    let route = hull_runtime::RouteId::from(route_id.as_str());
    let defaults = route_config
        .as_ref()
        .into_iter()
        .flat_map(|config| config.request_defaults.iter())
        .find(|(configured_route, _)| configured_route == &route)
        .map(|(_, defaults)| *defaults)
        .unwrap_or_default();
    let (effort, max_output_tokens) = send_request_defaults(
        defaults,
        explicit_route_override,
        compact.is_some(),
        *effort_override,
        *max_output_tokens_override,
    );
    if compact.is_none() {
        if explicit_route_override {
            let registered = runtime
                .is_route_registered(&route)
                .map_err(|error| CliError(format!("route preflight failed: {error}")))?;
            if !registered {
                return Err(CliError(format!(
                    "route {} is unavailable; no task was created",
                    route.as_str()
                )));
            }
        } else {
            let selection = runtime.seat_model_selection(project, seat_id).await?;
            let selected_status = if selection.selection.pending.is_some() {
                selection.pending_route.as_ref()
            } else {
                Some(&selection.current_route)
            };
            if !matches!(
                selected_status,
                Some(hull_runtime::SeatModelRouteStatus::Configured { .. })
            ) {
                return Err(CliError(
                    "the seat's selected route is unavailable; no task was created".into(),
                ));
            }
        }
    }
    if let Some(compact) = compact {
        return super::compact::dispatch(
            runtime,
            hull_runtime::CompactContextInput {
                project,
                seat: seat_id,
                route,
                what_to_keep: compact.what_to_keep,
                effort,
                max_output_tokens,
                cancellation: tokio_util::sync::CancellationToken::new(),
            },
        )
        .await;
    }
    let message = message.ok_or_else(|| CliError("seat message is unavailable".into()))?;
    let task = TaskId::new();
    let run = RunId::new();
    let input = runtime
        .write_task_execution_input_artifact(project, task, vec![message.clone()])
        .await?;
    if let Err(error) = runtime
        .create_task_with_input(
            project,
            task,
            text.lines()
                .next()
                .unwrap_or("CLI request")
                .chars()
                .take(160)
                .collect(),
            seat_id,
            input,
        )
        .await
    {
        return Err(CliError(format!(
            "task creation outcome for {task} is unknown: {error}. Check the task in Hull before resubmitting the message."
        )));
    }
    let scope = Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?;
    let progress = skill_install_progress(runtime, run)?;
    let result = if explicit_route_override {
        runtime
            .generate(
                seat_id,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((scope, task)),
                    route,
                    max_output_tokens,
                },
                vec![message],
                effort,
            )
            .await
    } else {
        runtime
            .generate_with_seat_model_selection(
                run,
                task,
                scope,
                seat_id,
                vec![message],
                max_output_tokens,
                effort,
            )
            .await
    };
    progress.abort();
    result.map_err(|error| generation_cli_error(error, task, seat_id))?;
    Ok(json!({ "seat": seat_id, "task": task, "run": run, "completed": true }))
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
    let selection = runtime.seat_model_selection(project, seat).await?;
    let target = SeatModelTarget::Explicit(SeatModelRoute::new(route_id).map_err(|error| {
        CliError(format!(
            "invalid configured route ID: {error}; no model change was made"
        ))
    })?);

    let updated_selection = runtime
        .request_seat_model_change(
            project,
            seat,
            selection.selection.revision,
            target,
        )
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
        hull_runtime::RuntimeError::SeatModelRouteUnavailable => CliError(format!(
            "task {task} was created with the full request saved. Its route changed or became unavailable before generation admission, so no provider request was sent. Correct the route, then resubmit the message with `seat {seat} send`."
        )),
        hull_runtime::RuntimeError::ProviderRoutePreflight(
            hull_runtime::ProviderError::MissingOAuthProfile,
        ) => CliError(format!(
            "task {task} was created with the full request saved, but there is no saved sign-in profile for this OAuth route. No provider request was sent. Sign in with `hull auth login`, then resubmit the message with `seat {seat} send`."
        )),
        hull_runtime::RuntimeError::ToolRoundLimit => CliError(format!(
            "task {task} was stopped at the configured unattended turn limit after its tools-off landing call. Review the saved run transcript and the decision in `hull inbox`, then provide guidance in a new turn for seat {seat}; do not resubmit the original request."
        )),
        error => CliError(format!(
            "task {task} was created with the full request saved, but its execution outcome is unknown: {error}. Check the run in Hull before resubmitting."
        )),
    }
}

fn send_request_defaults(
    defaults: ProviderRequestDefaults,
    explicit_route_override: bool,
    compact: bool,
    effort_override: Option<ProviderEffort>,
    max_output_tokens_override: Option<u32>,
) -> (Option<ProviderEffort>, Option<u32>) {
    let use_configured_defaults = explicit_route_override || compact;
    (
        effort_override.or_else(|| use_configured_defaults.then_some(defaults.effort).flatten()),
        max_output_tokens_override.or_else(|| {
            use_configured_defaults
                .then_some(defaults.max_output_tokens)
                .flatten()
        }),
    )
}

pub(super) async fn message_for_send(
    runtime: &Runtime,
    project: ProjectId,
    text: &str,
) -> Result<Message, CliError> {
    let trimmed_text = text.trim_start();
    if !trimmed_text.starts_with('/') {
        return Ok(Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        ));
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
        })?
        .ok_or_else(|| CliError("slash command could not be parsed".to_owned()))?;
    Ok(Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: expanded.instruction_layer,
            },
            ContentBlock::Text {
                text: expanded.original_message,
            },
        ],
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

#[cfg(test)]
mod tests {
    use super::{
        ProviderEffort, ProviderRequestDefaults, TaskId, generation_cli_error,
        send_request_defaults,
    };

    #[test]
    fn compact_uses_host_route_defaults_without_explicit_route_flags() {
        let defaults = ProviderRequestDefaults {
            effort: Some(ProviderEffort::High),
            max_output_tokens: Some(222),
        };
        assert_eq!(
            send_request_defaults(defaults, false, true, None, None),
            (Some(ProviderEffort::High), Some(222))
        );
    }

    #[test]
    fn authored_request_options_override_host_route_defaults() {
        let defaults = ProviderRequestDefaults {
            effort: Some(ProviderEffort::High),
            max_output_tokens: Some(222),
        };
        assert_eq!(
            send_request_defaults(defaults, false, true, Some(ProviderEffort::Low), Some(128),),
            (Some(ProviderEffort::Low), Some(128))
        );
    }

    #[test]
    fn route_change_error_identifies_saved_task_and_confirms_no_request_was_sent() {
        let task = TaskId::new();
        let seat = super::super::SeatId::new();
        let message = generation_cli_error(
            hull_runtime::RuntimeError::SeatModelRouteUnavailable,
            task,
            seat,
        )
        .to_string();

        assert!(message.contains(&task.to_string()));
        assert!(message.contains("full request saved"));
        assert!(message.contains("no provider request was sent"));
        assert!(message.contains(&format!("seat {seat} send")));
        assert!(!message.contains(" retry "));
    }

    #[test]
    fn generic_store_conflict_does_not_claim_provider_was_not_called() {
        let task = TaskId::new();
        let message = generation_cli_error(
            hull_runtime::RuntimeError::Store(hull_runtime::StoreError::RevisionConflict),
            task,
            super::super::SeatId::new(),
        )
        .to_string();

        assert!(message.contains(&task.to_string()));
        assert!(message.contains("full request saved"));
        assert!(message.contains("execution outcome is unknown"));
        assert!(!message.contains("no provider request was sent"));
        assert!(!message.contains("remains pending"));
    }

    #[test]
    fn provider_errors_without_preflight_provenance_keep_unknown_outcome_guidance() {
        let task = TaskId::new();
        let seat = super::super::SeatId::new();
        for error in [
            hull_runtime::RuntimeError::Provider(hull_runtime::ProviderError::Authentication),
            hull_runtime::RuntimeError::Provider(hull_runtime::ProviderError::MissingOAuthProfile),
        ] {
            let message = generation_cli_error(error, task, seat).to_string();

            assert!(message.contains("execution outcome is unknown"));
            assert!(message.contains("before resubmitting"));
            assert!(!message.contains("no provider request was sent"));
        }
    }

    #[test]
    fn turn_limit_reports_the_saved_stop_instead_of_an_unknown_outcome() {
        let task = TaskId::new();
        let seat = super::super::SeatId::new();
        let message = generation_cli_error(hull_runtime::RuntimeError::ToolRoundLimit, task, seat)
            .to_string();

        assert!(message.contains(&task.to_string()));
        assert!(message.contains("configured unattended turn limit"));
        assert!(message.contains("hull inbox"));
        assert!(message.contains("new turn"));
        assert!(message.contains("do not resubmit"));
        assert!(!message.contains("execution outcome is unknown"));
    }

    #[test]
    fn provider_error_detail_is_included_in_cli_error() {
        let message = generation_cli_error(
            hull_runtime::RuntimeError::Provider(hull_runtime::ProviderError::MaxTokens {
                max_output_tokens: 19,
            }),
            TaskId::new(),
            super::super::SeatId::new(),
        )
        .to_string();

        assert!(message.contains("The response reached its 19-token limit."));
    }

    #[test]
    fn scrubbed_provider_http_message_is_preserved_in_cli_error() {
        let error = hull_runtime::ProviderError::HttpResponse {
            status: 402,
            message: Some("Insufficient credit balance".to_owned()),
            source: Box::new(hull_runtime::ProviderError::Transient),
        };
        let message = generation_cli_error(
            hull_runtime::RuntimeError::Provider(error),
            TaskId::new(),
            super::super::SeatId::new(),
        )
        .to_string();

        assert!(message.contains("Insufficient credit balance"));
    }
}
