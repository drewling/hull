//! Seat-send requests and slash-command message expansion for the CLI.

use super::{
    AttemptId, CliError, CommandId, ContentBlock, ContentHash, DeliveryPolicy, Message, MessageId,
    Path, PathBuf, ProjectId, ProjectRelativePath, ProviderEffort, ProviderRequestDefaults,
    ROSTER_LIMIT, Role, RunId, Runtime, RuntimeCommand, Scope, SeatId, SeatModelRoute,
    SeatModelTarget, SourceRevision, TaskId, Timestamp, ViewAvailability, parse_id, undo,
};
use serde_json::{Value, json};
use std::{env, fs};

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) async fn send(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    seat_id: &str,
    text: &str,
    route_id: Option<&str>,
    source_path: Option<&Path>,
    effort_override: Option<ProviderEffort>,
    max_output_tokens_override: Option<u32>,
) -> Result<Value, CliError> {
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
    if super::is_undo_request(text) {
        if text.trim() != "/undo" {
            return Err(CliError("/undo takes no arguments".into()));
        }
        return undo(runtime, project, artifact_root, seat_id).await;
    }
    if super::is_model_request(text) {
        return select_model(runtime, project, seat_id, text).await;
    }
    let compact = crate::commands::parse_compact_command(text)
        .map_err(|error| CliError(error.to_string()))?;
    let message = if compact.is_none() {
        Some(message_for_send(runtime, project, text).await?)
    } else {
        None
    };
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
    if compact.is_some() {
        runtime
            .reconcile_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
    }
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let seat = snapshot
        .seats
        .iter()
        .find(|seat| seat.seat == seat_id)
        .ok_or_else(|| CliError("seat was not found in this project".into()))?;
    let generation = if compact.is_some() {
        let ViewAvailability::Available(generation) = seat.generation else {
            return Err(CliError(
                "seat generation is unknown; refresh the seat projection".into(),
            ));
        };
        generation
    } else {
        None
    };
    let now = Timestamp::now();
    let human_control = runtime
        .human_control_lease(project, seat_id, now)
        .await?
        .is_some();
    let blocked_reason = if human_control {
        Some("human control is active")
    } else {
        match seat.delivery.desired_policy {
            ViewAvailability::Available(DeliveryPolicy::Paused) => Some("delivery is paused"),
            ViewAvailability::Available(DeliveryPolicy::Automatic) => None,
            _ => Some("seat delivery state is unknown"),
        }
    };
    let command = CommandId::new();
    if compact.is_some() && blocked_reason.is_some() {
        return Err(CliError(
            "Cannot compact while delivery is paused or human control is active.".into(),
        ));
    }
    if let Some(reason) = blocked_reason {
        return Err(CliError(format!(
            "cannot send while {reason}; no task was created"
        )));
    }
    let explicit_route_override = route_id.is_some() || source_path.is_some();
    let operation_name = if compact.is_some() { "compact" } else { "send" };
    let route_config = if explicit_route_override || compact.is_some() {
        let data_dir = artifact_root
            .parent()
            .ok_or_else(|| CliError("artifact directory has no data directory".into()))?
            .to_path_buf();
        Some(
            runtime
                .blocking_call(move || Ok(crate::load_host_provider_routes(&data_dir)))
                .await?
                .map_err(|error| CliError(format!("load host provider routes: {error}")))?,
        )
    } else {
        None
    };
    let configured_default = route_config
        .as_ref()
        .and_then(|config| config.default_route.as_ref())
        .map(|route| route.as_str().to_owned());
    let route_id = route_id
        .map(str::to_owned)
        .or(configured_default)
        .or_else(|| {
            (compact.is_none() && !explicit_route_override).then_some("seat-model-selection".into())
        })
        .ok_or_else(|| {
            CliError(format!(
                "{operation_name} needs a default route in provider-routes.json or --route ID"
            ))
        })?;
    let route = hull_providers::RouteId::from(route_id.as_str());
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
        effort_override,
        max_output_tokens_override,
    );
    let explicit_source_revision = if explicit_route_override {
        let config = route_config.as_ref().ok_or_else(|| {
            CliError("explicit route override requires provider route configuration".into())
        })?;
        Some(if let Some(source_path) = source_path.as_ref() {
            let source_display = source_path.display().to_string();
            let source_path_buf = source_path.to_path_buf();
            let source = runtime
                .blocking_call(move || Ok(fs::read(source_path_buf)))
                .await?
                .map_err(|error| {
                    CliError(format!("read route source {source_display}: {error}"))
                })?;
            let source_relative = source_path
                .to_str()
                .ok_or_else(|| CliError("route source path must be UTF-8".into()))?;
            SourceRevision::new(
                ProjectRelativePath::new(source_relative)
                    .map_err(|error| CliError(error.to_string()))?,
                ContentHash::sha256(&source),
            )
        } else {
            config.route_source.clone().ok_or_else(|| {
                CliError(format!(
                    "{operation_name} needs a default route source in provider-routes.json or --source FILE"
                ))
            })?
        })
    } else {
        None
    };
    if compact.is_none() {
        if explicit_route_override {
            if explicit_source_revision.is_none() {
                return Err(CliError(
                    "explicit route override did not resolve a source revision".into(),
                ));
            }
            let registry = runtime
                .route_registry_snapshot()
                .map_err(|error| CliError(format!("route preflight failed: {error}")))?;
            if !route_is_registered(&registry, &route) {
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
                Some(crate::SeatModelRouteStatus::Configured { .. })
            ) {
                return Err(CliError(
                    "the seat's selected route is unavailable; no task was created".into(),
                ));
            }
        }
    }
    if let Some(compact) = compact {
        let (owner, acquired_holder) = if let Some(generation) = generation {
            (hull_core::OwnerFence::new(seat_id, generation), None)
        } else {
            let (owner, holder) =
                acquire_compact_owner(runtime, project, seat_id, command, now).await?;
            (owner, Some(holder))
        };
        return super::compact::start(
            runtime,
            crate::CompactContextInput {
                command_id: command,
                project,
                seat: seat_id,
                owner,
                route,
                what_to_keep: compact.what_to_keep,
                effort,
                max_output_tokens,
                cancellation: tokio_util::sync::CancellationToken::new(),
            },
            acquired_holder,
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
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: text
                .lines()
                .next()
                .unwrap_or("CLI request")
                .chars()
                .take(160)
                .collect(),
            queue_item: None,
            owner: seat_id,
            input,
        })
        .await
    {
        return Err(CliError(format!(
            "task creation outcome for {task} is unknown: {error}. Check the task in Hull before resubmitting the message."
        )));
    }
    let scope = Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?;
    let generate_command = CommandId::new();
    if explicit_route_override {
        let source_revision = explicit_source_revision.ok_or_else(|| {
            CliError("explicit route override did not resolve a source revision".into())
        })?;
        runtime
            .submit(RuntimeCommand::Generate {
                command_id: generate_command,
                run,
                attempt: AttemptId::new(),
                task,
                scope,
                owner: seat_id,
                route,
                route_source: source_revision,
                messages: vec![message],
                max_output_tokens,
                effort,
            })
            .await
            .map_err(|error| generation_cli_error(error, task, seat_id))?;
    } else {
        runtime
            .generate_with_seat_model_selection(
                generate_command,
                run,
                AttemptId::new(),
                task,
                scope,
                seat_id,
                vec![message],
                max_output_tokens,
                effort,
            )
            .await
            .map_err(|error| generation_cli_error(error, task, seat_id))?;
    }
    Ok(json!({ "seat": seat_id, "task": task, "run": run, "held": false, "completed": true }))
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
    let registry = runtime
        .route_registry_snapshot()
        .map_err(|error| CliError(format!("route preflight failed: {error}")))?;
    let source_revision = registry
        .host_settings
        .as_ref()
        .and_then(|settings| settings.route_source.clone())
        .ok_or_else(|| {
            CliError("provider route settings are unavailable; no model change was made".into())
        })?;
    let target = SeatModelTarget::Explicit(
        SeatModelRoute::new(route_id, source_revision).map_err(|error| {
            CliError(format!(
                "invalid configured route ID: {error}; no model change was made"
            ))
        })?,
    );
    let route = hull_providers::RouteId::from(route_id);
    if !route_is_registered(&registry, &route) {
        return Err(CliError(format!(
            "configured route {route_id} was not found or is unavailable; no model change was made"
        )));
    }

    let receipt = runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            selection.selection.revision,
            target,
        )
        .await
        .map_err(|error| match error {
            crate::RuntimeError::SeatModelRouteUnavailable => CliError(format!(
                "configured route {route_id} became unavailable; no model change was made"
            )),
            error => CliError(format!("model change failed: {error}")),
        })?;

    Ok(json!({
        "seat": seat,
        "route_id": route_id,
        "message": "Model selection saved for the next turn.",
        "selection": receipt.selection,
    }))
}

fn route_is_registered(registry: &crate::RouteRegistry, route: &hull_providers::RouteId) -> bool {
    registry
        .routes
        .get(route)
        .is_some_and(|configured| registry.providers.contains_key(&configured.provider))
}

pub(super) async fn acquire_compact_owner(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    command: CommandId,
    now: Timestamp,
) -> Result<(hull_core::OwnerFence, String), CliError> {
    runtime
        .reconcile_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
        .await?;
    let holder = super::compact::owner_holder(command);
    let expires_at = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5));
    let lease = runtime
        .acquire_owner(project, seat, holder.clone(), expires_at)
        .await?;
    Ok((lease.fence, holder))
}

fn generation_cli_error(error: crate::RuntimeError, task: TaskId, seat: SeatId) -> CliError {
    match error {
        crate::RuntimeError::SeatModelRouteUnavailable
        | crate::RuntimeError::ProviderRouteSettingsChanged => CliError(format!(
            "task {task} was created with the full request saved. Its route changed or became unavailable before generation admission, so no provider request was sent. Correct the route, then resubmit the message with `seat {seat} send`."
        )),
        crate::RuntimeError::ProviderRoutePreflight(
            hull_providers::ProviderError::MissingOAuthProfile,
        ) => CliError(format!(
            "task {task} was created with the full request saved, but there is no saved sign-in profile for this OAuth route. No provider request was sent. Sign in with `hull auth login`, then resubmit the message with `seat {seat} send`."
        )),
        crate::RuntimeError::ToolRoundLimit => CliError(format!(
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
    if !text.trim_start().starts_with('/') {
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
    let invocation = match registry.parse(text) {
        Ok(Some(invocation)) => {
            if let Some(source) = invocation.entry.source.as_deref()
                && let Some(diagnostic) =
                    matching_command_diagnostic(&registry, &invocation.entry.name, Some(source))
            {
                return Err(command_diagnostic_error(&invocation.entry.name, diagnostic));
            }
            invocation
        }
        Ok(None) => return Err(CliError("slash command could not be parsed".to_owned())),
        Err(crate::commands::CommandError::NotFound) => {
            if let Some(name) = requested_command_name(text)
                && let Some(diagnostic) = matching_command_diagnostic(&registry, name, None)
            {
                return Err(command_diagnostic_error(name, diagnostic));
            }
            return Err(CliError("command is not available".to_owned()));
        }
        Err(error) => return Err(CliError(error.to_string())),
    };
    if invocation.entry.kind == crate::commands::CommandKind::BuiltIn {
        return Err(CliError(format!(
            "built-in command /{} is not supported by seat send; use /help for available CLI operations",
            invocation.entry.name
        )));
    }
    let expanded = registry
        .expand(&invocation, registry.project_root())
        .map_err(|error| CliError(error.to_string()))?;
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

fn requested_command_name(text: &str) -> Option<&str> {
    text.trim_start()
        .strip_prefix('/')?
        .split_whitespace()
        .next()
}

fn matching_command_diagnostic<'a>(
    registry: &'a crate::commands::CommandRegistry,
    name: &str,
    source: Option<&Path>,
) -> Option<&'a crate::commands::CommandDiagnostic> {
    registry.diagnostics().iter().find(|diagnostic| {
        diagnostic.kind == crate::commands::CommandDiagnosticKind::Definition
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
    diagnostic: &crate::commands::CommandDiagnostic,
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
        let message =
            generation_cli_error(crate::RuntimeError::SeatModelRouteUnavailable, task, seat)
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
            crate::RuntimeError::Store(hull_store::StoreError::RevisionConflict),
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
            crate::RuntimeError::Provider(hull_providers::ProviderError::Authentication),
            crate::RuntimeError::Provider(hull_providers::ProviderError::MissingOAuthProfile),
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
        let message =
            generation_cli_error(crate::RuntimeError::ToolRoundLimit, task, seat).to_string();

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
            crate::RuntimeError::Provider(hull_providers::ProviderError::MaxTokens {
                max_output_tokens: 19,
            }),
            TaskId::new(),
            super::super::SeatId::new(),
        )
        .to_string();

        assert!(message.contains("The response reached its 19-token limit."));
    }
}
