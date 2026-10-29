//! Seat-send requests and slash-command message expansion for the CLI.

use super::{
    Actor, ArtifactRef, AttemptId, CliError, CommandId, ContentBlock, ContentHash, DeliveryPolicy,
    HeldDeliveryId, HeldDeliveryInput, HeldDeliveryReason, HeldDeliverySource, Message, MessageId,
    Path, PathBuf, ProjectId, ProjectRelativePath, ProviderEffort, ROSTER_LIMIT, Role, RunId,
    Runtime, RuntimeCommand, Scope, SeatId, SourceRevision, TaskId, Timestamp, ViewAvailability,
    json_error, parse_id,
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
    let compact = crate::commands::parse_compact_command(text)
        .map_err(|error| CliError(error.to_string()))?;
    let message = if compact.is_none() {
        Some(message_for_send(runtime, project, text).await?)
    } else {
        None
    };
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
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
    if compact.is_some() && generation.is_none() {
        return Err(CliError(
            "seat generation is unknown; refresh the seat projection".into(),
        ));
    }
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
    let effort =
        effort_override.or_else(|| explicit_route_override.then_some(defaults.effort).flatten());
    let max_output_tokens = max_output_tokens_override.or_else(|| {
        explicit_route_override
            .then_some(defaults.max_output_tokens)
            .flatten()
    });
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
    if let Some(compact) = compact {
        let generation = generation.ok_or_else(|| {
            CliError("seat generation is unknown; refresh the seat projection".into())
        })?;
        let receipt = runtime
            .compact_context(crate::CompactContextInput {
                command_id: command,
                project,
                seat: seat_id,
                owner: hull_core::OwnerFence::new(seat_id, generation),
                route,
                what_to_keep: compact.what_to_keep,
                effort,
                max_output_tokens,
                cancellation: tokio_util::sync::CancellationToken::new(),
            })
            .await
            .map_err(|error| CliError(format!("conversation compaction failed: {error}")))?;
        return Ok(json!({
            "compacted": true,
            "seat": seat_id,
            "revision": receipt.revision,
            "covered_messages": receipt.covered_message_count,
        }));
    }
    let message = message.ok_or_else(|| CliError("seat message is unavailable".into()))?;
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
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
            queue_item: hull_core::QueueItemId::new(),
            owner: seat_id,
        })
        .await?;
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
            .await?;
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
            .await?;
    }
    Ok(json!({ "seat": seat_id, "task": task, "run": run, "held": false, "completed": true }))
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
            "built-in command /{} is available from the app command palette, not seat send",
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
