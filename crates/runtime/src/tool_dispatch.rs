use super::bounded_process::{ProcessRunConfig, run_bounded_process};
use super::{
    PreToolUseSpec, Runtime, RuntimeError, ToolExecutionContext, ToolFailure, tool_outcome_class,
    validate_tool_backend,
};
use crate::{
    project_edit, project_list_dir, project_mutation::ProjectMutationContext, project_search,
    skill_tool, tool_schema, tools::ToolBackend,
};
use hull_core::{
    AttemptId, CommandId, ContentHash, EffectId, RunContext, Timestamp, ToolCall, ToolOutcome,
};
use hull_providers::ProviderError;
use tokio_util::sync::CancellationToken;

impl Runtime {
    #[allow(
        clippy::too_many_lines,
        reason = "The intent, dispatch marker, execution and settlement sequence must remain auditable in one broker path."
    )]
    #[tracing::instrument(
        name = "runtime.tool",
        skip_all,
        fields(
            run_id = %context.run,
            attempt_id = %attempt,
            tool_call_id = %call.id(),
            tool_round,
        )
    )]
    pub(super) async fn dispatch_tool(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        mut call: ToolCall,
        tool_round: u64,
        transcript_sequence: &mut u64,
        cancellation: CancellationToken,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        let project = context.scope.project();
        let registration = self
            .inner
            .tools
            .get(&(Some(project), call.name().to_owned()))
            .or_else(|| self.inner.tools.get(&(None, call.name().to_owned())))
            .cloned();
        let Some(registration) = registration else {
            if self
                .inner
                .tools
                .keys()
                .any(|(tool_project, name)| *tool_project != Some(project) && name == call.name())
            {
                return Ok((
                    call.clone(),
                    hull_core::ToolResult::new(
                        call.id(),
                        EffectId::new(),
                        ToolOutcome::Denied {
                            reason: "tool is not authorized for this project".into(),
                        },
                    ),
                ));
            }
            return Err(RuntimeError::UnknownTool);
        };
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
        if call.provider_call_id().is_none()
            || (!is_mcp
                && !tool_schema::tool_arguments_match(
                    &registration.schema().schema,
                    call.arguments(),
                ))
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
        if let Some(paths) = self.inner.hook_config_paths.clone() {
            match self
                .run_pre_tool_use_hooks(PreToolUseSpec {
                    paths: &paths,
                    context,
                    attempt,
                    schema: &registration.schema().schema,
                    call: call.clone(),
                    sequence: transcript_sequence,
                    cancellation: cancellation.clone(),
                })
                .await?
            {
                Ok(transformed) => call = transformed,
                Err(outcome) => {
                    return Ok((
                        call.clone(),
                        hull_core::ToolResult::new(call.id(), EffectId::new(), outcome),
                    ));
                }
            }
        }
        if let ToolBackend::Mcp { project, .. } = &registration.backend
            && *project != context.scope.project()
        {
            return Ok((
                call.clone(),
                hull_core::ToolResult::new(
                    call.id(),
                    EffectId::new(),
                    ToolOutcome::Denied {
                        reason: "MCP server is not authorized for this project".into(),
                    },
                ),
            ));
        }
        validate_tool_backend(&registration.backend, context, &call)?;
        let project_shell_root = if matches!(&registration.backend, ToolBackend::ProjectShell)
            && matches!(
                call.arguments()
                    .get("action")
                    .and_then(serde_json::Value::as_str),
                None | Some("run" | "start")
            ) {
            let roster = self.project_roster(project, 1).await?;
            let root = roster.project.root;
            let root = self
                .blocking_call(move || {
                    let root = match root {
                        Some(root) => root,
                        None => {
                            std::env::current_dir().map_err(|_| RuntimeError::InvalidProjectRoot)?
                        }
                    };
                    let root = std::fs::canonicalize(root)
                        .map_err(|_| RuntimeError::InvalidProjectRoot)?;
                    if !root.is_dir() {
                        return Err(RuntimeError::InvalidProjectRoot);
                    }
                    Ok(root)
                })
                .await?;
            Some(root)
        } else {
            None
        };

        let arguments = serde_json::to_vec(call.arguments())
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let arguments_hash = ContentHash::sha256(&arguments);
        let effect = EffectId::new();
        let run = context.run;
        let fence = context.owner;
        let call_id = call.id();
        let tool_name = call.name().to_owned();
        if !is_mcp {
            let arguments_hash = arguments_hash.clone();
            self.store_call(move |store| {
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect,
                    call_id,
                    &tool_name,
                    arguments_hash.clone(),
                    fence,
                )
            })
            .await?;

            if cancellation.is_cancelled() {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            let effect_for_dispatch = effect;
            self.store_call(move |store| {
                store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
                store.mark_effect_dispatched(CommandId::new(), effect_for_dispatch, fence)
            })
            .await
            .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        }

        let outcome = if cancellation.is_cancelled() && !is_mcp {
            ToolOutcome::Unknown {
                reason: "dispatch was admitted but execution did not start".into(),
            }
        } else if let ToolBackend::ProjectFileRead { project, root } = &registration.backend {
            match self
                .project_file_read(
                    *project,
                    root.clone(),
                    context,
                    tool_round,
                    &call,
                    cancellation.clone(),
                )
                .await
            {
                Ok(outcome) => outcome,
                Err(_) => ToolOutcome::Error {
                    code: "file_read_failed".into(),
                    message: "project file could not be read".into(),
                },
            }
        } else if let ToolBackend::ProjectFileWrite { project, root } = &registration.backend {
            self.project_file_write(
                *project,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectEdit { project, root } = &registration.backend {
            project_edit::edit(
                self,
                *project,
                root.clone(),
                context,
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectApplyPatch { project, root } = &registration.backend {
            self.apply_project_patch(
                *project,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectGrep { project, root } = &registration.backend {
            project_search::grep(*project, root.clone(), context, &call, cancellation.clone()).await
        } else if let ToolBackend::ProjectGlob { project, root } = &registration.backend {
            project_search::glob(*project, root.clone(), context, &call, cancellation.clone()).await
        } else if let ToolBackend::ProjectListDir { project, root } = &registration.backend {
            project_list_dir::list_dir(*project, root.clone(), context, &call, cancellation.clone())
                .await
        } else if let ToolBackend::Skill { user_root } = &registration.backend {
            let roster = self.project_roster(project, 1).await?;
            let project_root = roster.project.root;
            let user_root = user_root.clone();
            let name = call.arguments()["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            skill_tool::dispatch(
                cancellation.clone(),
                self.blocking_call(move || {
                    Ok(skill_tool::load(project_root.as_deref(), &user_root, &name))
                }),
            )
            .await
        } else if matches!(&registration.backend, ToolBackend::ProjectShell) {
            self.execute_project_shell(project_shell_root, context, &call, cancellation.clone())
                .await
        } else if let ToolBackend::BoundedProcess {
            project,
            root,
            executable,
            fixed_args,
            timeout,
            max_input_bytes,
            max_output_bytes,
        } = &registration.backend
        {
            run_bounded_process(
                ProcessRunConfig {
                    project: *project,
                    root: root.clone(),
                    executable: executable.clone(),
                    fixed_args: fixed_args.clone(),
                    stdin_data: Some(
                        call.arguments()["input"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                    timeout: *timeout,
                    environment: Vec::new(),
                    max_input_bytes: *max_input_bytes,
                    max_output_bytes: *max_output_bytes,
                    capture_error_output: false,
                },
                context,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::Mcp {
            session,
            catalog_revision,
            ..
        } = &registration.backend
        {
            self.invoke_mcp_tool(
                context,
                attempt,
                &call,
                effect,
                arguments_hash,
                &registration.schema().schema_hash,
                catalog_revision,
                session,
                cancellation,
            )
            .await?
        } else {
            match &registration.backend {
                ToolBackend::Host(tool) => match tool
                    .invoke(
                        ToolExecutionContext {
                            run: context.clone(),
                            attempt,
                            effect,
                        },
                        call.clone(),
                        cancellation,
                    )
                    .await
                {
                    Ok(ToolOutcome::Cancelled) => ToolOutcome::Unknown {
                        reason: "tool execution was cancelled after dispatch admission".into(),
                    },
                    Ok(outcome) => outcome,
                    Err(ToolFailure) => ToolOutcome::Unknown {
                        reason: "tool execution returned no definitive outcome".into(),
                    },
                },
                _ => ToolOutcome::Error {
                    code: "tool_backend_unavailable".into(),
                    message: "registered tool backend could not be invoked".into(),
                },
            }
        };
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "tool execution finished"
        );
        let effect_for_settlement = effect;
        let recorded_dispatch_fence = fence;
        let outcome_for_settlement = outcome.clone();
        self.store_call(move |store| {
            store.settle_effect(
                CommandId::new(),
                effect_for_settlement,
                outcome_for_settlement,
                recorded_dispatch_fence,
            )
        })
        .await
        .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        Ok((call, hull_core::ToolResult::new(call_id, effect, outcome)))
    }
}
