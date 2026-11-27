mod mcp;
mod validation;

use super::{
    NativeSearchContext, PreToolUseSpec, Runtime, RuntimeError, ToolExecutionContext, ToolFailure,
    tool_outcome_class,
};
use crate::{
    tool_schema,
    tools::{RuntimeTool, ToolBackend, invalid_tool_arguments},
};
use hull_core::{McpCall, Timestamp};
use hull_core::{ProjectId, ToolCall, ToolOutcome};
use hull_mcp::{McpError, McpSession};
use hull_providers::ProviderError;
use std::path::Path;
use tokio_util::sync::CancellationToken;
use validation::validate_tool_backend;

pub(super) async fn invoke_runtime_tool(
    tool: &dyn RuntimeTool,
    context: ToolExecutionContext,
    call: ToolCall,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> ToolOutcome {
    match tool
        .invoke_with_native_search(context, call, cancellation, native_search)
        .await
    {
        Ok(outcome) => outcome,
        Err(ToolFailure) => ToolOutcome::Error {
            code: "tool_failed".into(),
            message: "tool execution failed; check state before retrying".into(),
        },
    }
}

fn not_dispatched(
    call: &ToolCall,
    outcome: ToolOutcome,
) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
    Ok((call.clone(), hull_core::ToolResult::new(call.id(), outcome)))
}

async fn dispatch_host_tool(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: ToolCall,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
    let (call, outcome) =
        crate::tools::host::dispatch(runtime, context, call, cancellation, native_search).await?;
    let result = hull_core::ToolResult::new(call.id(), outcome);
    Ok((call, result))
}

impl Runtime {
    #[expect(
        clippy::too_many_lines,
        reason = "One linear validate-then-dispatch path."
    )]
    #[tracing::instrument(
        name = "runtime.tool",
        skip_all,
        fields(
            run_id = %execution_context.run.run,
            attempt_id = %execution_context.attempt,
            tool_call_id = %call.id(),
            tool_round = execution_context.tool_round,
        )
    )]
    pub(super) async fn dispatch_tool(
        &self,
        execution_context: ToolExecutionContext,
        mut call: ToolCall,
        cancellation: CancellationToken,
        native_search: Option<NativeSearchContext>,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        let context = &execution_context.run;
        let attempt = execution_context.attempt;
        let call_id = call.id();
        let targetable_tool = matches!(
            call.name(),
            "project.read_file"
                | "project.write_file"
                | "project.edit"
                | "project.apply_patch"
                | "project.grep"
                | "project.glob"
                | "project.list_missions"
                | "project.rename_pod"
                | "project.set_seat_pod"
                | "shell"
                | "add_mcp_server"
                | "remove_mcp_server"
        );
        let target_argument = targetable_tool
            .then(|| call.arguments().get("project_id").cloned())
            .flatten();
        let targeted_project = match target_argument.as_ref() {
            Some(value) => match serde_json::from_value::<ProjectId>(value.clone()) {
                Ok(project) => Some(project),
                Err(_) => {
                    return not_dispatched(
                        &call,
                        crate::tools::tool_error(
                            "invalid_tool_arguments",
                            "project_id must identify a project.",
                        ),
                    );
                }
            },
            None => None,
        };
        if let Some(project) = targeted_project {
            let caller = (context.run, attempt, context.owner);
            if self
                .store_call(move |store| {
                    store.validate_project_target_for_run_owner(project, caller)
                })
                .await
                .is_err()
            {
                return not_dispatched(
                    &call,
                    crate::tools::tool_error(
                        "not_authorized",
                        "The run or target project is unavailable.",
                    ),
                );
            }
        }
        if matches!(call.name(), "todo" | "github_skill_install" | "code_mode") {
            return dispatch_host_tool(self, execution_context, call, cancellation, native_search)
                .await;
        }
        let host_mcp_registration = execution_context
            .host_mcp_tool
            .as_ref()
            .filter(|_| context.project().is_none() && !targetable_tool)
            .and_then(|tool| match &tool.backend {
                ToolBackend::Mcp { project, .. } if tool.schema().name == call.name() => {
                    Some((*project, tool.clone()))
                }
                _ => None,
            });
        let host_mcp_project = host_mcp_registration.as_ref().map(|(project, _)| *project);
        if let Some(project) = host_mcp_project {
            let caller = (context.run, attempt, context.owner);
            self.store_call(move |store| {
                store.validate_project_target_for_run_owner(project, caller)
            })
            .await?;
        }
        let project = match targeted_project
            .or_else(|| context.project())
            .or(host_mcp_project)
        {
            Some(project) => project,
            None if targetable_tool => {
                return not_dispatched(
                    &call,
                    crate::tools::tool_error(
                        "project_required",
                        "Select a target project using project_id.",
                    ),
                );
            }
            None if matches!(
                call.name(),
                "project.cancel_own_routine"
                    | "project.cancel_work"
                    | "project.complete_work"
                    | "project.create_own_routine"
                    | "project.create_routine"
                    | "project.list_own_routines"
                    | "project.read_work_outcome"
                    | "project.set_working_directory"
                    | "project.update_lead_seat_instructions"
            ) =>
            {
                return not_dispatched(
                    &call,
                    crate::tools::tool_error(
                        "project_required",
                        "This tool requires an active project seat run.",
                    ),
                );
            }
            None => {
                return dispatch_host_tool(
                    self,
                    execution_context,
                    call,
                    cancellation,
                    native_search,
                )
                .await;
            }
        };
        let root_independent_file_tool = match call.name() {
            "project.read_file" | "project.write_file" | "project.edit" => call
                .arguments()
                .get("path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| Path::new(path).is_absolute()),
            "project.apply_patch" => call
                .arguments()
                .get("patch")
                .and_then(serde_json::Value::as_str)
                .is_some_and(crate::project_apply_patch::patch_targets_are_absolute),
            _ => false,
        };
        let bound_project_root = if root_independent_file_tool {
            None
        } else {
            Some(match self.bound_project_root(project).await {
                Ok(root) => root,
                Err(RuntimeError::ProjectRootChanged) => {
                    return not_dispatched(&call, ToolOutcome::Error {
                        code: "invalid_project_root".into(),
                        message: "The registered project root has changed or is unavailable; no tool was run.".into(),
                    });
                }
                Err(error) => return Err(error),
            })
        };
        let stored_root = if root_independent_file_tool {
            Some(self.project_roster_internal(project, 1).await?.project.root)
        } else {
            None
        };
        if matches!(
            call.name(),
            "list_projects"
                | "answer_decision"
                | "project.list_dir"
                | "project.create_pod"
                | "project.create_seat"
                | "project.create_mission"
                | "project.create_slice"
                | "project.rename_seat"
                | "add_mcp_server"
                | "remove_mcp_server"
        ) {
            return dispatch_host_tool(self, execution_context, call, cancellation, native_search)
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
        let registration = host_mcp_registration
            .map(|(_, tool)| tool)
            .or(project_registration)
            .or_else(|| {
                self.inner
                    .tools
                    .get(&(Some(project), call.name().to_owned()))
                    .cloned()
            });
        let registration = if registration.is_none() && call.name() == "skill" {
            self.project_skill_registration(project).await
        } else {
            registration
        };
        let registration = registration.or_else(|| {
            self.inner
                .tools
                .get(&(None, call.name().to_owned()))
                .cloned()
        });
        let registration = registration.or_else(|| {
            if targeted_project.is_some() {
                bound_project_root
                    .as_ref()
                    .map(|root| root.path())
                    .or(stored_root.as_deref())
                    .and_then(|root| match call.name() {
                        "project.read_file" => {
                            Some(crate::ToolRegistration::project_file_read(project, root))
                        }
                        "project.write_file" => {
                            Some(crate::ToolRegistration::project_file_write(project, root))
                        }
                        "project.edit" => {
                            Some(crate::ToolRegistration::project_edit(project, root))
                        }
                        "project.apply_patch" => {
                            Some(crate::ToolRegistration::project_apply_patch(project, root))
                        }
                        "project.grep" => {
                            Some(crate::ToolRegistration::project_grep(project, root))
                        }
                        "project.glob" => {
                            Some(crate::ToolRegistration::project_glob(project, root))
                        }
                        "project.list_missions" => {
                            Some(crate::ToolRegistration::project_list_missions(project))
                        }
                        "project.rename_pod" => {
                            Some(crate::ToolRegistration::project_rename_pod(project))
                        }
                        "project.set_seat_pod" => {
                            Some(crate::ToolRegistration::project_set_seat_pod(project))
                        }
                        "shell" => Some(crate::ToolRegistration::project_shell(project)),
                        _ => None,
                    })
            } else {
                None
            }
        });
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
                return not_dispatched(
                    &call,
                    ToolOutcome::Denied {
                        reason: "tool is not authorized for this project".into(),
                    },
                );
            }
            return Err(RuntimeError::UnknownTool);
        };
        let project_root = match bound_project_root.as_ref() {
            Some(root) => root.path().to_path_buf(),
            None => match &registration.backend {
                ToolBackend::Host(_)
                    if matches!(
                        call.name(),
                        "project.read_file"
                            | "project.write_file"
                            | "project.edit"
                            | "project.apply_patch"
                    ) =>
                {
                    stored_root
                        .clone()
                        .ok_or(RuntimeError::ProjectRootChanged)?
                }
                _ => return Err(RuntimeError::ProjectRootChanged),
            },
        };
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
        if call.provider_call_id().is_none()
            || (!is_mcp
                && !tool_schema::tool_arguments_match(
                    &registration.schema().schema,
                    call.arguments(),
                ))
        {
            return not_dispatched(&call, invalid_tool_arguments());
        }
        if let Some(paths) = self.hook_paths_for_run(context.project()) {
            let hook_result = self
                .run_pre_tool_use_hooks(PreToolUseSpec {
                    paths: &paths,
                    context,
                    attempt,
                    schema: &registration.schema().schema,
                    call: call.clone(),
                    cancellation: cancellation.clone(),
                })
                .await;
            let hook_result = match hook_result {
                Ok(result) => result,
                Err(RuntimeError::Provider(ProviderError::Cancelled)) => {
                    return not_dispatched(&call, ToolOutcome::Cancelled);
                }
                Err(RuntimeError::InvalidToolArguments) => {
                    return not_dispatched(&call, invalid_tool_arguments());
                }
                Err(error) => return Err(error),
            };
            match hook_result {
                Ok(transformed) => call = transformed,
                Err(outcome) => return not_dispatched(&call, outcome),
            }
        }
        if let ToolBackend::Mcp { project, .. } = &registration.backend
            && Some(*project) != context.project().or(host_mcp_project)
        {
            return not_dispatched(
                &call,
                ToolOutcome::Denied {
                    reason: "MCP server is not authorized for this project".into(),
                },
            );
        }
        if (targetable_tool && call.arguments().get("project_id") != target_argument.as_ref())
            || (targeted_project.is_some()
                && !(targetable_tool
                    && matches!(&registration.backend, ToolBackend::Host(tool) if tool.project_scope() == Some(project))))
        {
            return not_dispatched(
                &call,
                crate::tools::tool_error(
                    "not_authorized",
                    "The selected project changed during dispatch.",
                ),
            );
        }
        if validate_tool_backend(&registration.backend, context, &call).is_err() {
            return not_dispatched(&call, invalid_tool_arguments());
        }
        if cancellation.is_cancelled() {
            return not_dispatched(&call, ToolOutcome::Cancelled);
        }

        let activity_guard = if cancellation.is_cancelled() || is_mcp {
            None
        } else {
            let description = if !targetable_tool
                && registration.skill_user_root.is_none()
                && matches!(
                    &registration.backend,
                    ToolBackend::Host(_) | ToolBackend::BuiltinWeb(_)
                ) {
                None
            } else {
                crate::tool_activity::description(call.name())
            };
            self.inner.tool_activity.begin(
                context.run,
                attempt,
                call.id(),
                description.map(str::to_owned),
            )
        };
        let outcome = match &registration.backend {
            ToolBackend::Mcp {
                session,
                catalog_revision,
                ..
            } => {
                let activity_registry = self.inner.tool_activity.clone();
                let activity_run = context.run;
                let activity_call = call.id();
                let deadline = Timestamp::now()
                    .as_utc()
                    .checked_add(jiff::SignedDuration::from_secs(30))
                    .ok()
                    .and_then(Timestamp::from_utc)
                    .ok_or(RuntimeError::McpCallRejected)?;
                let request = McpCall::new(
                    context.clone(),
                    call.clone(),
                    catalog_revision.clone(),
                    registration.schema().schema_hash.clone(),
                    deadline,
                );
                let request = if let Some(project) = host_mcp_project {
                    self.bound_project_root(project).await?;
                    let caller = (context.run, attempt, context.owner);
                    self.store_call(move |store| {
                        store.validate_project_target_for_run_owner(project, caller)
                    })
                    .await?;
                    let current = self.inner.project_host_contexts.read().is_ok_and(|contexts| {
                        contexts.get(&project).and_then(|context| context.tools.get(call.name())).is_some_and(|tool| {
                            tool.schema().schema_hash == registration.schema().schema_hash
                                && matches!(&tool.backend, ToolBackend::Mcp { project: bound, session: current_session, catalog_revision: current_revision }
                                    if *bound == project && std::sync::Arc::ptr_eq(current_session, session) && current_revision == catalog_revision)
                        })
                    });
                    if !current {
                        return not_dispatched(&call, ToolOutcome::Denied {
                            reason: "MCP tools changed. Send a new message to use the current catalog.".into(),
                        });
                    }
                    request.with_host_mcp_project(project)
                } else {
                    request
                };
                mcp::invoke_mcp_tool(&request, session, cancellation, move || {
                    activity_registry.begin(activity_run, attempt, activity_call, None)
                })
                .await?
            }
            ToolBackend::Host(_) | ToolBackend::BuiltinWeb(_) if cancellation.is_cancelled() => {
                ToolOutcome::Cancelled
            }
            ToolBackend::Host(tool) | ToolBackend::BuiltinWeb(tool) => {
                let mut tool_execution_context = execution_context.clone();
                tool_execution_context.project_root = Some(project_root);
                invoke_runtime_tool(
                    tool.as_ref(),
                    tool_execution_context,
                    call.clone(),
                    cancellation,
                    native_search,
                )
                .await
            }
        };
        drop(activity_guard);
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "tool execution finished"
        );
        Ok((call, hull_core::ToolResult::new(call_id, outcome)))
    }
}
