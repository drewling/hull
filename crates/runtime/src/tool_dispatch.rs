mod mcp;
mod validation;

use super::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use super::hook_runtime::{PreToolUseRejection, PreToolUseRetryState};
use super::project_shell::validate_project_shell_arguments;
use super::{
    NativeSearchContext, PreToolUseSpec, Runtime, RuntimeError, StoreError, ToolExecutionContext,
    ToolFailure, tool_outcome_class,
};
use crate::team_composition;
use crate::{
    project_edit, project_list_dir,
    project_mutation::{self, ProjectMutationContext},
    project_search, skill_tool, tool_schema,
    tools::ToolBackend,
};
use hull_core::{
    AttemptId, CommandId, ContentHash, EffectId, McpCall, ProjectId, ProjectRelativePath,
    RunContext, ToolCall, ToolCallNoDispatchOutcome, ToolOutcome,
};
use hull_mcp::{EffectBroker, InvocationError, McpError, McpSession};
use hull_providers::ProviderError;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio_util::sync::CancellationToken;
use validation::validate_tool_backend;

impl Runtime {
    pub(super) async fn record_tool_call_not_dispatched(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        outcome: ToolCallNoDispatchOutcome,
    ) -> Result<(), RuntimeError> {
        let input = hull_store::RecordToolCallNotDispatchedInput {
            command_id: CommandId::new(),
            run: context.run,
            attempt,
            call: call.id(),
            category: hull_core::tool_activity::classify_tool_name(call.name()),
            outcome,
            owner: context.owner,
        };
        self.store_call(move |store| store.record_tool_call_not_dispatched(input))
            .await?;
        Ok(())
    }

    pub(super) async fn record_completed_work_tool_call_not_dispatched(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        outcome_revision: u64,
    ) -> Result<(), RuntimeError> {
        let input = hull_store::RecordToolCallNotDispatchedInput {
            command_id: CommandId::from_uuid(call.id().as_uuid()),
            run: context.run,
            attempt,
            call: call.id(),
            category: hull_core::tool_activity::classify_tool_name(call.name()),
            outcome: ToolCallNoDispatchOutcome::NotDispatched,
            owner: context.owner,
        };
        self.store_call(move |store| {
            store.record_completed_work_tool_call_not_dispatched(input, outcome_revision)
        })
        .await?;
        Ok(())
    }

    async fn not_dispatched_result(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        no_dispatch_outcome: ToolCallNoDispatchOutcome,
        outcome: ToolOutcome,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        self.record_tool_call_not_dispatched(context, attempt, call, no_dispatch_outcome)
            .await?;
        Ok((
            call.clone(),
            hull_core::ToolResult::new(call.id(), None, outcome),
        ))
    }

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
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn dispatch_tool(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        mut call: ToolCall,
        tool_round: u64,
        cancellation: CancellationToken,
        operation: ProjectId,
        native_search: Option<NativeSearchContext>,
        retry_state: &mut PreToolUseRetryState,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        let project = context.scope.project();
        let pending_mutation_snapshots = self
            .store_call(move |store| store.project_has_pending_mutation_snapshots(project))
            .await?;
        if pending_mutation_snapshots {
            return self
                .not_dispatched_result(
                    context,
                    attempt,
                    &call,
                    ToolCallNoDispatchOutcome::Error,
                    ToolOutcome::Error {
                        code: "recovery_required".into(),
                        message: "A previous project patch could not be rolled back safely. No further tools will run until project recovery is resolved.".into(),
                    },
                )
                .await;
        }
        let project_registration =
            self.inner
                .project_host_contexts
                .read()
                .ok()
                .and_then(|contexts| {
                    contexts
                        .get(&project)
                        .and_then(|context| context.tools.get(call.name()).cloned())
                });
        let registration = project_registration
            .or_else(|| {
                self.inner
                    .tools
                    .get(&(Some(project), call.name().to_owned()))
                    .cloned()
            })
            .or_else(|| {
                self.inner
                    .tools
                    .get(&(None, call.name().to_owned()))
                    .cloned()
            });
        let registration = if registration.is_none() && call.name() == "skill" {
            self.project_skill_registration(project).await
        } else {
            registration
        };
        let Some(registration) = registration else {
            let context_has_other_tool =
                self.inner
                    .project_host_contexts
                    .read()
                    .is_ok_and(|contexts| {
                        contexts.iter().any(|(tool_project, context)| {
                            *tool_project != project && context.tools.contains_key(call.name())
                        })
                    });
            if context_has_other_tool
                || self.inner.tools.keys().any(|(tool_project, name)| {
                    *tool_project != Some(project) && name == call.name()
                })
            {
                return self
                    .not_dispatched_result(
                        context,
                        attempt,
                        &call,
                        ToolCallNoDispatchOutcome::Denied,
                        ToolOutcome::Denied {
                            reason: "tool is not authorized for this project".into(),
                        },
                    )
                    .await;
            }
            self.record_tool_call_not_dispatched(
                context,
                attempt,
                &call,
                ToolCallNoDispatchOutcome::Error,
            )
            .await?;
            return Err(RuntimeError::UnknownTool);
        };
        let required_lead_project = registration.backend.requires_project_lead();
        if let Some(lead_project) = required_lead_project
            && (lead_project != project
                || !self
                    .active_project_lead_matches(lead_project, context.run, context.owner)
                    .await?)
        {
            return self
                .not_dispatched_result(
                    context,
                    attempt,
                    &call,
                    ToolCallNoDispatchOutcome::Denied,
                    ToolOutcome::Denied {
                        reason: "project team management is unavailable to this seat".to_owned(),
                    },
                )
                .await;
        }
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
        if call.provider_call_id().is_none()
            || (!is_mcp
                && !tool_schema::tool_arguments_match(
                    &registration.schema().schema,
                    call.arguments(),
                ))
        {
            return self
                .not_dispatched_result(
                    context,
                    attempt,
                    &call,
                    ToolCallNoDispatchOutcome::Error,
                    ToolOutcome::Error {
                        code: "invalid_tool_arguments".into(),
                        message: "tool arguments are invalid; correct them and try again".into(),
                    },
                )
                .await;
        }
        if let Some(paths) = self.hook_paths_for_project(context.scope.project()) {
            let hook_result = self
                .run_pre_tool_use_hooks(PreToolUseSpec {
                    paths: &paths,
                    context,
                    attempt,
                    schema: &registration.schema().schema,
                    call: call.clone(),
                    cancellation: cancellation.clone(),
                    retry_state,
                })
                .await;
            let hook_result = match hook_result {
                Ok(result) => result,
                Err(RuntimeError::Provider(ProviderError::Cancelled)) => {
                    return self
                        .not_dispatched_result(
                            context,
                            attempt,
                            &call,
                            ToolCallNoDispatchOutcome::Cancelled,
                            ToolOutcome::Cancelled,
                        )
                        .await;
                }
                Err(RuntimeError::InvalidToolArguments) => {
                    return self
                        .not_dispatched_result(
                            context,
                            attempt,
                            &call,
                            ToolCallNoDispatchOutcome::Error,
                            ToolOutcome::Error {
                                code: "invalid_tool_arguments".into(),
                                message: "tool arguments are invalid; correct them and try again"
                                    .into(),
                            },
                        )
                        .await;
                }
                Err(error) => return Err(error),
            };
            match hook_result {
                Ok(transformed) => call = transformed,
                Err(PreToolUseRejection {
                    no_dispatch_outcome,
                    outcome,
                }) => {
                    return self
                        .not_dispatched_result(
                            context,
                            attempt,
                            &call,
                            no_dispatch_outcome,
                            outcome,
                        )
                        .await;
                }
            }
        }
        if let ToolBackend::Mcp { project, .. } = &registration.backend
            && *project != context.scope.project()
        {
            return self
                .not_dispatched_result(
                    context,
                    attempt,
                    &call,
                    ToolCallNoDispatchOutcome::Denied,
                    ToolOutcome::Denied {
                        reason: "MCP server is not authorized for this project".into(),
                    },
                )
                .await;
        }
        if let Err(error) = validate_tool_backend(&registration.backend, context, &call) {
            if matches!(error, RuntimeError::InvalidToolArguments) {
                return self
                    .not_dispatched_result(
                        context,
                        attempt,
                        &call,
                        ToolCallNoDispatchOutcome::Error,
                        ToolOutcome::Error {
                            code: "invalid_tool_arguments".into(),
                            message: "tool arguments are invalid; correct them and try again"
                                .into(),
                        },
                    )
                    .await;
            }
            return Err(error);
        }
        let project_shell_root = if matches!(&registration.backend, ToolBackend::ProjectShell)
            && matches!(
                call.arguments()
                    .get("action")
                    .and_then(serde_json::Value::as_str),
                None | Some("run" | "start")
            ) {
            let roster = self.project_roster(project, 1).await?;
            let root = roster.project.root;
            let has_registered_root = root.is_some();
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
            let registered_root = has_registered_root.then_some(root.as_path());
            let working_directory = self
                .resolved_seat_working_directory(project, context.owner, registered_root)
                .await?;
            Some(working_directory.unwrap_or(root))
        } else {
            None
        };

        if cancellation.is_cancelled() {
            return self
                .not_dispatched_result(
                    context,
                    attempt,
                    &call,
                    ToolCallNoDispatchOutcome::Cancelled,
                    ToolOutcome::Cancelled,
                )
                .await;
        }

        let arguments = serde_json::to_vec(call.arguments())
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let arguments_hash = ContentHash::sha256(&arguments);
        let effect = EffectId::new();
        let run = context.run;
        let owner = context.owner;
        let call_id = call.id();
        let tool_name = call.name().to_owned();
        if !is_mcp {
            let arguments_hash_for_intent = arguments_hash.clone();
            let intent_result = if let Some(lead_project) = required_lead_project {
                self.store_call(move |store| {
                    store.record_project_lead_effect_intent(
                        CommandId::new(),
                        run,
                        attempt,
                        effect,
                        call_id,
                        &tool_name,
                        arguments_hash_for_intent,
                        owner,
                        lead_project,
                    )
                })
                .await
            } else {
                self.store_call(move |store| {
                    store.record_effect_intent(
                        CommandId::new(),
                        run,
                        attempt,
                        effect,
                        call_id,
                        &tool_name,
                        arguments_hash_for_intent,
                        owner,
                    )
                })
                .await
            };
            if let Err(error) = intent_result {
                let is_definitive_lead_denial = required_lead_project.is_some()
                    && matches!(
                        &error,
                        RuntimeError::Store(
                            StoreError::ProjectLeadUnavailable
                                | StoreError::InvalidProjectLeadDesignation
                                | StoreError::ProjectNotFound
                        )
                    );
                if is_definitive_lead_denial {
                    return self
                        .not_dispatched_result(
                            context,
                            attempt,
                            &call,
                            ToolCallNoDispatchOutcome::Denied,
                            ToolOutcome::Denied {
                                reason: "project team management is unavailable to this seat"
                                    .to_owned(),
                            },
                        )
                        .await;
                }
                return Err(error);
            }

            if cancellation.is_cancelled() {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            let effect_for_dispatch = effect;
            let admission = self
                .store_call(move |store| {
                    store.mark_effect_dispatched(CommandId::new(), effect_for_dispatch, owner)
                })
                .await;
            if admission.is_err() {
                self.inner.tool_activity.publish_call_event(
                    context.run,
                    attempt,
                    call.id(),
                    Some(effect),
                    super::tool_activity::ToolCallActivityStage::AdmissionUncertain,
                );
                return Err(RuntimeError::EffectOutcomeUncertain);
            }
            self.inner.tool_activity.publish_call_event(
                context.run,
                attempt,
                call.id(),
                Some(effect),
                super::tool_activity::ToolCallActivityStage::DispatchAdmitted,
            );
        }

        let activity_guard = if cancellation.is_cancelled() || is_mcp {
            None
        } else {
            self.inner
                .tool_activity
                .begin(context.run, attempt, call.id())
        };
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
                &ProjectMutationContext::new(context.clone(), tool_round, operation)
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
                &ProjectMutationContext::new(context.clone(), tool_round, operation)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectApplyPatch { project, root } = &registration.backend {
            self.apply_project_patch(
                *project,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round, operation)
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
        } else if let ToolBackend::Skill {
            project_root: registered_project_root,
            user_root,
        } = &registration.backend
        {
            let roster = self.project_roster(project, 1).await?;
            let project_root = registered_project_root
                .as_ref()
                .filter(|(registered_project, _)| *registered_project == project)
                .map(|(_, root)| root.clone())
                .or(roster.project.root);
            let user_root = user_root.clone();
            let arguments = call
                .arguments()
                .as_object()
                .ok_or(RuntimeError::InvalidToolArguments)?;
            let name = arguments
                .get("name")
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or(RuntimeError::InvalidToolArguments)
                })
                .transpose()?;
            skill_tool::dispatch(
                cancellation.clone(),
                self.blocking_call(move || {
                    Ok(skill_tool::invoke(
                        project_root.as_deref(),
                        user_root.as_deref(),
                        name.as_deref(),
                    ))
                }),
            )
            .await
        } else if let ToolBackend::ProjectCreatePod { project } = &registration.backend {
            team_composition::create_pod(
                self,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCreateSeat { project } = &registration.backend {
            team_composition::create_seat(
                self,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectSetSeatPod { project } = &registration.backend {
            team_composition::set_seat_pod(
                self,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectUpdateLeadSeatInstructions { project, root } =
            &registration.backend
        {
            crate::portable_instruction_update::update(
                self,
                *project,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round, operation)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectSetWorkingDirectory { root, .. } = &registration.backend {
            crate::seat_working_directory_tool::set_working_directory(
                self,
                root.clone(),
                context,
                attempt,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectRenamePod { project } = &registration.backend {
            team_composition::rename_pod(
                self,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectRenameSeat { project } = &registration.backend {
            team_composition::rename_seat(
                self,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectDelegateWork { .. } = &registration.backend {
            crate::tools::delegation::delegate_work(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectHandoffWork { .. } = &registration.backend {
            crate::tools::handoff::handoff_work(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCompleteWork { .. } = &registration.backend {
            crate::tools::work_outcome::complete_work(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCancelWork { .. } = &registration.backend {
            crate::tools::work_outcome::cancel_work(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectListSeats { project } = &registration.backend {
            team_composition::list_project_seats(self, *project, &call, cancellation.clone()).await
        } else if let ToolBackend::ProjectListActiveWork { project } = &registration.backend {
            team_composition::list_project_active_work(self, *project, cancellation.clone()).await
        } else if let ToolBackend::ProjectReadTaskResult { project } = &registration.backend {
            team_composition::read_project_task_result(
                self,
                *project,
                context.owner,
                context.run,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectListMissions { project } = &registration.backend {
            team_composition::list_project_missions(self, *project, cancellation.clone()).await
        } else if let ToolBackend::ProjectCreateMission { project } = &registration.backend {
            team_composition::create_mission(
                self,
                *project,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCreateSlice { project } = &registration.backend {
            team_composition::create_slice(
                self,
                *project,
                context.run,
                context.owner,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectReadSeatPlan { project } = &registration.backend {
            team_composition::read_project_seat_plan(
                self,
                *project,
                context.owner,
                context.run,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCreateRoutine { .. } = &registration.backend {
            crate::tools::routine::create_routine(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCreateOwnRoutine { .. } = &registration.backend {
            crate::tools::routine::create_own_routine(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectListOwnRoutines { .. } = &registration.backend {
            crate::tools::routine::list_own_routines(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectCancelOwnRoutine { .. } = &registration.backend {
            crate::tools::routine::cancel_own_routine(
                self,
                ToolExecutionContext {
                    run: context.clone(),
                    attempt,
                    effect,
                },
                &call,
                cancellation.clone(),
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
            run_bounded_process_with_output(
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
                    timeout: Some(*timeout),
                    environment: Vec::new(),
                    max_input_bytes: *max_input_bytes,
                    max_output_bytes: *max_output_bytes,
                    capture_error_output: false,
                },
                context,
                cancellation.clone(),
                None,
            )
            .await
        } else if let ToolBackend::Mcp {
            session,
            catalog_revision,
            ..
        } = &registration.backend
        {
            let activity_registry = self.inner.tool_activity.clone();
            let activity_run = context.run;
            let activity_call = call.id();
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
                move || activity_registry.begin(activity_run, attempt, activity_call),
            )
            .await?
        } else {
            match &registration.backend {
                ToolBackend::Host(tool) => match tool
                    .invoke_with_native_search(
                        ToolExecutionContext {
                            run: context.clone(),
                            attempt,
                            effect,
                        },
                        call.clone(),
                        cancellation,
                        native_search,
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
        drop(activity_guard);
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "tool execution finished"
        );
        let effect_for_settlement = effect;
        let recorded_dispatch_seat = owner;
        let outcome_for_settlement = outcome.clone();
        self.store_call(move |store| {
            store.settle_effect(
                CommandId::new(),
                effect_for_settlement,
                outcome_for_settlement,
                recorded_dispatch_seat,
            )
        })
        .await
        .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        Ok((
            call,
            hull_core::ToolResult::new(call_id, Some(effect), outcome),
        ))
    }

    async fn project_file_write(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if cancellation.is_cancelled() {
            return ToolOutcome::Unknown {
                reason: "write was admitted but did not start".into(),
            };
        }
        let Ok(path) =
            ProjectRelativePath::new(call.arguments()["path"].as_str().unwrap_or_default())
        else {
            return ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path is invalid".into(),
            };
        };
        let file_contents = call.arguments()["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let expected_hash = call.arguments()["expected_hash"]
            .as_str()
            .map(|value| ContentHash::new(value.to_owned()))
            .transpose();
        let Ok(expected_hash) = expected_hash else {
            return ToolOutcome::Error {
                code: "invalid_hash".into(),
                message: "expected content hash is invalid".into(),
            };
        };
        let bytes = file_contents.into_bytes();
        match self
            .write_project_file_for_turn(
                project,
                root,
                context,
                path,
                expected_hash,
                bytes,
                cancellation,
            )
            .await
        {
            Ok(Some(result)) => project_mutation::project_write_outcome(&result),
            Ok(None) => ToolOutcome::Error {
                code: "write_conflict".into(),
                message: "project file changed before the write could be installed".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                ProviderError::Cancelled,
            ))) => ToolOutcome::Unknown {
                reason: "write was admitted but did not start".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Runtime(
                RuntimeError::EffectOutcomeUncertain,
            )) => ToolOutcome::Unknown {
                reason: "project write may have completed; check the file before retrying".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::InvalidPath) => ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path or root is invalid".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Io) => ToolOutcome::Error {
                code: "write_failed".into(),
                message: "project file could not be atomically replaced".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Runtime(_)) => ToolOutcome::Error {
                code: "write_failed".into(),
                message: "project file could not be written".into(),
            },
        }
    }
}
