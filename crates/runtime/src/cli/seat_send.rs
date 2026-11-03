//! Seat-send requests and slash-command message expansion for the CLI.

use super::{
    Actor, ArtifactRef, AttemptId, CliError, CommandId, ContentBlock, ContentHash, DeliveryPolicy,
    HeldDeliveryId, HeldDeliveryInput, HeldDeliveryReason, HeldDeliverySource, Message, MessageId,
    Path, PathBuf, ProjectId, ProjectRelativePath, ProviderEffort, ProviderRequestDefaults,
    ROSTER_LIMIT, Role, RunId, Runtime, RuntimeCommand, Scope, SeatId, SourceRevision, TaskId,
    Timestamp, ViewAvailability, json_error, parse_id, undo,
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
    persist_held_delivery: bool,
) -> Result<Value, CliError> {
    if let Some(query) = crate::commands::parse_saved_compact_query(text)
        .map_err(|error| CliError(error.to_string()))?
    {
        if route_id.is_some()
            || source_path.is_some()
            || effort_override.is_some()
            || max_output_tokens_override.is_some()
        {
            return Err(CliError(
                "Saved compaction discovery is read-only; omit generation overrides.".into(),
            ));
        }
        let seat = parse_id::<SeatId>(seat_id, "seat")?;
        return super::compact::saved(runtime, project, seat, query.after).await;
    }
    if let Some(command) = crate::commands::parse_compact_retry_command(text)
        .map_err(|error| CliError(error.to_string()))?
    {
        if route_id.is_some()
            || source_path.is_some()
            || effort_override.is_some()
            || max_output_tokens_override.is_some()
        {
            return Err(CliError("A compact retry uses its saved payload; omit route, source and generation overrides.".into()));
        }
        let seat = parse_id::<SeatId>(seat_id, "seat")?;
        return super::compact::retry(runtime, project, seat, command).await;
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
    let ViewAvailability::Available(generation) = seat.generation else {
        return Err(CliError(
            "seat generation is unknown; refresh the seat projection".into(),
        ));
    };
    let ViewAvailability::Available(control_revision) = seat.delivery.control_revision else {
        return Err(CliError("seat control revision is unknown".into()));
    };
    let now = Timestamp::now();
    let human_control = runtime
        .human_control_lease(project, seat_id, now)
        .await?
        .is_some();
    let held_reason = if human_control {
        Some(HeldDeliveryReason::HumanControlActive)
    } else {
        match seat.delivery.desired_policy {
            ViewAvailability::Available(DeliveryPolicy::Paused) => {
                Some(HeldDeliveryReason::DeliveryPaused)
            }
            ViewAvailability::Available(DeliveryPolicy::Automatic) => None,
            _ => Some(HeldDeliveryReason::ControlStateUnknown),
        }
    };
    let command = CommandId::new();
    if compact.is_some() && held_reason.is_some() {
        return Err(CliError(
            "Cannot compact while delivery is paused or human control is active.".into(),
        ));
    }
    if held_reason.is_some() && !persist_held_delivery {
        return Err(CliError(
            "pipe mode cannot continue while delivery is paused or human control is active".into(),
        ));
    }
    if let Some(reason) = held_reason {
        if route_id.is_some()
            || source_path.is_some()
            || effort_override.is_some()
            || max_output_tokens_override.is_some()
        {
            return Err(CliError(
                "cannot hold a seat send with --route, --source, --effort, or --max-output-tokens; after handback, submit the message again with the desired options"
                    .into(),
            ));
        }
        let message = message.as_ref().ok_or_else(|| {
            CliError("Cannot persist a compact command as a held message.".into())
        })?;
        let delivery = HeldDeliveryId::new();
        let relative = ProjectRelativePath::new(format!("cli/held/{delivery}.json"))
            .map_err(|error| CliError(error.to_string()))?;
        let bytes = serde_json::to_vec(&message).map_err(json_error)?;
        let destination = artifact_root.join(relative.as_str());
        let parent = destination
            .parent()
            .ok_or_else(|| CliError("held message path has no parent".into()))?;
        let parent = parent.to_path_buf();
        runtime
            .blocking_call(move || Ok(fs::create_dir_all(parent)))
            .await?
            .map_err(|error| CliError(format!("create held message directory: {error}")))?;
        let (bytes, write_result) = runtime
            .blocking_call(move || {
                let result = fs::write(destination, &bytes);
                Ok((bytes, result))
            })
            .await?;
        write_result.map_err(|error| CliError(format!("persist held message: {error}")))?;
        let payload = ArtifactRef {
            path: relative,
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".to_owned()),
        };
        runtime
            .record_held_delivery(
                command,
                HeldDeliveryInput {
                    id: delivery,
                    project,
                    seat: seat_id,
                    expected_generation: generation,
                    source: HeldDeliverySource {
                        actor: Actor::User,
                        command,
                    },
                    payload,
                    reason,
                    expected_control_revision: control_revision,
                },
            )
            .await?;
        return Ok(
            json!({ "seat": seat_id, "held": true, "delivery": delivery, "reason": reason }),
        );
    }
    let explicit_route_override = route_id.is_some() || source_path.is_some();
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
            CliError("send needs a default route in provider-routes.json or --route ID".into())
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
                CliError(
                    "send needs a default route source in provider-routes.json or --source FILE"
                        .into(),
                )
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
            let route_is_registered = registry
                .routes
                .get(&route)
                .is_some_and(|configured| registry.providers.contains_key(&configured.provider));
            if !route_is_registered {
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
    let retry_options = if explicit_route_override {
        crate::workflows::CliTaskRetryOptions::ExplicitRoute {
            route: route.as_str().to_owned(),
            source_revision: explicit_source_revision.clone().ok_or_else(|| {
                CliError("explicit route override did not resolve a source revision".into())
            })?,
            authored_effort: effort_override,
            authored_max_output_tokens: max_output_tokens_override,
            effective_effort: effort,
            effective_max_output_tokens: max_output_tokens,
        }
    } else {
        crate::workflows::CliTaskRetryOptions::SeatSelected {
            authored_effort: effort_override,
            authored_max_output_tokens: max_output_tokens_override,
        }
    };
    let input = runtime
        .write_cli_task_execution_input_artifact(
            project,
            task,
            vec![message.clone()],
            retry_options,
        )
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
            "task creation outcome for {task} is unknown: {error}. Check `hull task input {task}` before resubmitting the message."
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

pub(super) async fn retry(
    runtime: &Runtime,
    project: ProjectId,
    seat: &str,
    task: &str,
) -> Result<Value, CliError> {
    let seat = parse_id::<SeatId>(seat, "seat")?;
    let task = parse_id::<TaskId>(task, "task")?;
    let input = runtime
        .retryable_cli_task_execution_input(project, task, seat)
        .await
        .map_err(|error| {
            if matches!(&error, crate::RuntimeError::TaskRetryOptionsUnavailable) {
                CliError(format!(
                    "task {task} input is still available with `task input {task}`, but it predates safe retry-option pinning and cannot be retried without risking a different request; resubmit with `seat {seat} send` and the intended options"
                ))
            } else {
                CliError(error.to_string())
            }
        })?;
    let run = RunId::new();
    let scope = Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?;
    match input.retry {
        crate::workflows::CliTaskRetryOptions::SeatSelected {
            authored_effort,
            authored_max_output_tokens,
        } => {
            runtime
                .generate_with_seat_model_selection(
                    CommandId::new(),
                    run,
                    AttemptId::new(),
                    task,
                    scope,
                    seat,
                    input.messages,
                    authored_max_output_tokens,
                    authored_effort,
                )
                .await
                .map_err(|error| generation_cli_error(error, task, seat))?;
        }
        crate::workflows::CliTaskRetryOptions::ExplicitRoute {
            route,
            source_revision,
            effective_effort,
            effective_max_output_tokens,
            ..
        } => {
            runtime
                .submit(RuntimeCommand::Generate {
                    command_id: CommandId::new(),
                    run,
                    attempt: AttemptId::new(),
                    task,
                    scope,
                    owner: seat,
                    route: hull_providers::RouteId::from(route.as_str()),
                    route_source: source_revision,
                    messages: input.messages,
                    max_output_tokens: effective_max_output_tokens,
                    effort: effective_effort,
                })
                .await
                .map_err(|error| generation_cli_error(error, task, seat))?;
        }
    }
    Ok(json!({ "seat": seat, "task": task, "run": run, "retried": true }))
}

fn generation_cli_error(error: crate::RuntimeError, task: TaskId, seat: SeatId) -> CliError {
    match error {
        crate::RuntimeError::SeatModelRouteUnavailable
        | crate::RuntimeError::ProviderRouteSettingsChanged => CliError(format!(
            "task {task} was created with the full request saved. Its route changed or became unavailable before generation admission, so no provider request was sent. Inspect it with `task input {task}` and retry this same task with `seat {seat} retry {task}` after correcting the route."
        )),
        crate::RuntimeError::ProviderRoutePreflight(
            hull_providers::ProviderError::MissingOAuthProfile,
        ) => CliError(format!(
            "task {task} was created with the full request saved, but there is no saved sign-in profile for this OAuth route. No provider request was sent. Sign in with `hull auth login`, inspect the saved input with `task input {task}` before deciding whether to retry, then retry this same task with `seat {seat} retry {task}`."
        )),
        error => CliError(format!(
            "task {task} was created with the full request saved, but its execution outcome is unknown: {error}. Inspect it with `task input {task}` before deciding whether to retry."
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
    let invocation = registry
        .parse(text)
        .map_err(|error| CliError(error.to_string()))?
        .ok_or_else(|| CliError("slash command could not be parsed".to_owned()))?;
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
    fn route_change_error_identifies_saved_task_input_and_same_task_retry() {
        let task = TaskId::new();
        let seat = super::super::SeatId::new();
        let message =
            generation_cli_error(crate::RuntimeError::SeatModelRouteUnavailable, task, seat)
                .to_string();

        assert!(message.contains(&task.to_string()));
        assert!(message.contains("full request saved"));
        assert!(message.contains("no provider request was sent"));
        assert!(message.contains(&format!("task input {task}")));
        assert!(message.contains(&format!("seat {seat} retry {task}")));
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
            assert!(message.contains("before deciding whether to retry"));
            assert!(!message.contains("no provider request was sent"));
        }
    }
}
