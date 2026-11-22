mod mcp;
mod validation;

use super::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use super::project_shell::validate_project_shell_arguments;
use super::{
    NativeSearchContext, PreToolUseSpec, Runtime, RuntimeError, ToolExecutionContext, ToolFailure,
    tool_outcome_class,
};
use crate::team_composition;
use crate::{
    project_edit, project_mutation, project_search, skill_tool, tool_schema, tools::ToolBackend,
};
use hull_core::{ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_core::{McpCall, Timestamp};
use hull_mcp::{McpError, McpSession};
use hull_providers::ProviderError;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use validation::validate_tool_backend;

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
    not_dispatched(&call, outcome)
}

impl Runtime {
    #[expect(
        clippy::too_many_arguments,
        reason = "One dispatch needs its execution context, call, round, cancellation, and optional search context."
    )]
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
            tool_round,
        )
    )]
    pub(super) async fn dispatch_tool(
        &self,
        execution_context: ToolExecutionContext,
        mut call: ToolCall,
        tool_round: u64,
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
                | "shell"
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
        if matches!(call.name(), "todo" | "github_skill_install") {
            return dispatch_host_tool(self, execution_context, call, cancellation, native_search)
                .await;
        }
        let project = match targeted_project.or_else(|| context.project()) {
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
        let stored_root = if targeted_project.is_some() && root_independent_file_tool {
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
        let registration = project_registration.or_else(|| {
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
                        "shell" => Some(crate::ToolRegistration::project_shell()),
                        _ => None,
                    })
            } else {
                None
            }
        });
        let Some(mut registration) = registration else {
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
                ToolBackend::ProjectFileRead { root, .. }
                | ToolBackend::ProjectFileWrite { root, .. }
                | ToolBackend::ProjectEdit { root, .. }
                | ToolBackend::ProjectApplyPatch { root, .. } => root.clone(),
                _ => return Err(RuntimeError::ProjectRootChanged),
            },
        };
        if bound_project_root.is_some() {
            match &mut registration.backend {
                ToolBackend::ProjectFileRead { root, .. }
                | ToolBackend::ProjectFileWrite { root, .. }
                | ToolBackend::ProjectEdit { root, .. }
                | ToolBackend::ProjectGrep { root, .. }
                | ToolBackend::ProjectGlob { root, .. }
                | ToolBackend::ProjectApplyPatch { root, .. }
                | ToolBackend::ProjectUpdateLeadSeatInstructions { root, .. }
                | ToolBackend::ProjectSetWorkingDirectory { root, .. } => {
                    root.clone_from(&project_root)
                }
                ToolBackend::Skill {
                    project_root: root, ..
                } => *root = Some((project, project_root.clone())),
                _ => {}
            }
        }
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
        if call.provider_call_id().is_none()
            || (!is_mcp
                && !tool_schema::tool_arguments_match(
                    &registration.schema().schema,
                    call.arguments(),
                ))
        {
            return not_dispatched(
                &call,
                ToolOutcome::Error {
                    code: "invalid_tool_arguments".into(),
                    message: "tool arguments are invalid; correct them and try again".into(),
                },
            );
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
                    return not_dispatched(
                        &call,
                        ToolOutcome::Error {
                            code: "invalid_tool_arguments".into(),
                            message: "tool arguments are invalid; correct them and try again"
                                .into(),
                        },
                    );
                }
                Err(error) => return Err(error),
            };
            match hook_result {
                Ok(transformed) => call = transformed,
                Err(outcome) => return not_dispatched(&call, outcome),
            }
        }
        if let ToolBackend::Mcp { project, .. } = &registration.backend
            && Some(*project) != context.project()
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
                && !(matches!(&registration.backend, ToolBackend::ProjectFileRead { project: registered, .. } | ToolBackend::ProjectFileWrite { project: registered, .. } | ToolBackend::ProjectEdit { project: registered, .. } | ToolBackend::ProjectApplyPatch { project: registered, .. } | ToolBackend::ProjectGrep { project: registered, .. } | ToolBackend::ProjectGlob { project: registered, .. } if *registered == project)
                    || matches!(&registration.backend, ToolBackend::ProjectShell)))
        {
            return not_dispatched(
                &call,
                crate::tools::tool_error(
                    "not_authorized",
                    "The selected project changed during dispatch.",
                ),
            );
        }
        if let Err(error) =
            validate_tool_backend(&registration.backend, context, &call, targeted_project)
        {
            if matches!(error, RuntimeError::InvalidToolArguments) {
                return not_dispatched(
                    &call,
                    ToolOutcome::Error {
                        code: "invalid_tool_arguments".into(),
                        message: "tool arguments are invalid; correct them and try again".into(),
                    },
                );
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
            let working_directory = if context.project() == Some(project) {
                self.resolved_seat_working_directory(
                    project,
                    context.owner,
                    Some(project_root.as_path()),
                )
                .await?
            } else {
                None
            };
            Some(working_directory.unwrap_or_else(|| project_root.clone()))
        } else {
            None
        };

        if cancellation.is_cancelled() {
            return not_dispatched(&call, ToolOutcome::Cancelled);
        }

        let activity_guard = if cancellation.is_cancelled() || is_mcp {
            None
        } else {
            let description = if matches!(
                &registration.backend,
                ToolBackend::Host(_)
                    | ToolBackend::BuiltinWeb(_)
                    | ToolBackend::BoundedProcess { .. }
            ) {
                None
            } else {
                crate::tool_activity::description(call.name())
            };
            self.inner
                .tool_activity
                .begin(context.run, attempt, call.id(), description)
        };
        let tool_execution_context = execution_context.clone();
        let outcome = if cancellation.is_cancelled() && !is_mcp {
            ToolOutcome::Cancelled
        } else if let ToolBackend::ProjectFileRead { project, root } = &registration.backend {
            match self
                .project_file_read(
                    (*project, targeted_project.is_some()),
                    root.clone(),
                    context,
                    tool_round,
                    &call,
                    cancellation,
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
            self.project_file_write(*project, root.clone(), context, &call, cancellation)
                .await
        } else if let ToolBackend::ProjectEdit { project, root } = &registration.backend {
            project_edit::edit(
                self,
                (*project, targeted_project.is_some()),
                root.clone(),
                context,
                tool_round,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectApplyPatch { project, root } = &registration.backend {
            self.apply_project_patch(
                (*project, targeted_project.is_some()),
                root.clone(),
                context,
                tool_round,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectGrep { project, .. } = &registration.backend {
            let root = bound_project_root
                .as_ref()
                .ok_or(RuntimeError::ProjectRootChanged)?
                .clone();
            let search_context = project_search::ProjectSearchContext::from_dispatch(
                *project,
                root,
                context.project(),
                targeted_project,
            );
            project_search::grep(search_context, &call, cancellation).await
        } else if let ToolBackend::ProjectGlob { project, .. } = &registration.backend {
            let root = bound_project_root
                .as_ref()
                .ok_or(RuntimeError::ProjectRootChanged)?
                .clone();
            let search_context = project_search::ProjectSearchContext::from_dispatch(
                *project,
                root,
                context.project(),
                targeted_project,
            );
            project_search::glob(search_context, &call, cancellation).await
        } else if let ToolBackend::Skill {
            project_root: registered_project_root,
            user_root,
        } = &registration.backend
        {
            let roster = self.project_roster_internal(project, 1).await?;
            let project_root = registered_project_root
                .as_ref()
                .filter(|(registered_project, _)| *registered_project == project)
                .map_or(roster.project.root, |(_, root)| root.clone());
            let user_root = user_root.clone();
            let config_path =
                crate::skill_management::configuration_path(&self.inner.artifact_root);
            let config_lock = Arc::clone(&self.inner.skill_config_lock);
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
                cancellation,
                self.blocking_call(move || {
                    let _guard = config_lock
                        .lock()
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                    let registry = crate::skill_management::configured_registry(
                        &config_path,
                        Some(project),
                        Some(&project_root),
                        user_root.as_deref(),
                    )?;
                    Ok(skill_tool::invoke_registry(
                        &registry,
                        user_root.is_none(),
                        name.as_deref(),
                    ))
                }),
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
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectUpdateLeadSeatInstructions { project, root } =
            &registration.backend
        {
            crate::portable_instruction_update::update(
                self,
                *project,
                root.clone(),
                context,
                tool_round,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectSetWorkingDirectory { root, .. } = &registration.backend {
            crate::seat_working_directory_tool::set_working_directory(
                self,
                root.clone(),
                context,
                attempt,
                &call,
                cancellation,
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
                cancellation,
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
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectSendMessage { .. } = &registration.backend {
            crate::tools::messaging::send_message(self, tool_execution_context, &call).await
        } else if let ToolBackend::ProjectCompleteWork { .. } = &registration.backend {
            crate::tools::work_outcome::complete_work(
                self,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectCancelWork { .. } = &registration.backend {
            crate::tools::work_outcome::cancel_work(
                self,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectListSeats { project } = &registration.backend {
            if call.arguments().get("project_id").is_some() {
                team_composition::list_seats_of_project(
                    self,
                    (context.run, context.owner),
                    &call,
                    cancellation,
                )
                .await
            } else {
                team_composition::list_project_seats(self, *project, &call, cancellation).await
            }
        } else if let ToolBackend::ProjectListActiveWork { project } = &registration.backend {
            if call.arguments().get("project_id").is_none() {
                team_composition::list_project_active_work(
                    self,
                    *project,
                    (context.run, context.owner),
                    &call,
                    cancellation,
                )
                .await
            } else {
                team_composition::list_active_work_of_project(
                    self,
                    (context.run, attempt, context.owner),
                    &call,
                    cancellation,
                )
                .await
            }
        } else if let ToolBackend::ProjectReadTaskResult { project } = &registration.backend {
            team_composition::read_project_task_result(
                self,
                *project,
                context.owner,
                context.run,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectReadWorkOutcome { project } = &registration.backend {
            team_composition::read_project_work_outcome(
                self,
                *project,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectListMissions { project } = &registration.backend {
            team_composition::list_project_missions(self, *project, cancellation).await
        } else if let ToolBackend::ProjectCreateRoutine { .. } = &registration.backend {
            crate::tools::routine::create_routine(self, tool_execution_context, &call, cancellation)
                .await
        } else if let ToolBackend::ProjectCreateOwnRoutine { .. } = &registration.backend {
            crate::tools::routine::create_own_routine(
                self,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectListOwnRoutines { .. } = &registration.backend {
            crate::tools::routine::list_own_routines(
                self,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await
        } else if let ToolBackend::ProjectCancelOwnRoutine { .. } = &registration.backend {
            crate::tools::routine::cancel_own_routine(
                self,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await
        } else if matches!(&registration.backend, ToolBackend::ProjectShell) {
            let authority = if targeted_project.is_some() {
                super::bounded_process::ProcessAuthority::TargetedProject {
                    source: context.project(),
                    run: context.run,
                    owner: context.owner,
                }
            } else {
                super::bounded_process::ProcessAuthority::Project(project)
            };
            self.execute_project_shell(
                (project_shell_root, project, authority),
                context,
                &call,
                cancellation,
            )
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
            let bounded_root = root.clone();
            if !self
                .blocking_call(move || Ok(hull_store::validate_project_root(&bounded_root).is_ok()))
                .await?
            {
                return not_dispatched(&call, ToolOutcome::Error {
                    code: "invalid_project_root".into(),
                    message: "The registered process root has changed or is unavailable; no tool was run.".into(),
                });
            }
            let Some(environment) = self.inner.shell_environment.as_ref() else {
                return not_dispatched(
                    &call,
                    ToolOutcome::Error {
                        code: "shell_environment_unavailable".into(),
                        message: "Login shell environment is unavailable; command was not started."
                            .into(),
                    },
                );
            };
            run_bounded_process_with_output(
                ProcessRunConfig {
                    authority: super::bounded_process::ProcessAuthority::Project(*project),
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
                    environment: environment.values.clone(),
                    max_input_bytes: *max_input_bytes,
                    max_output_bytes: *max_output_bytes,
                    capture_error_output: false,
                },
                context,
                cancellation,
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
            mcp::invoke_mcp_tool(&request, session, cancellation, move || {
                activity_registry.begin(activity_run, attempt, activity_call, None)
            })
            .await?
        } else {
            match &registration.backend {
                ToolBackend::Host(tool) | ToolBackend::BuiltinWeb(tool) => match tool
                    .invoke_with_native_search(
                        tool_execution_context,
                        call.clone(),
                        cancellation,
                        native_search,
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(ToolFailure) => ToolOutcome::Error {
                        code: "tool_failed".into(),
                        message: "tool execution failed; check state before retrying".into(),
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
        Ok((call, hull_core::ToolResult::new(call_id, outcome)))
    }

    async fn project_file_write(
        &self,
        project: ProjectId,
        root: PathBuf,
        run: &hull_core::RunContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if cancellation.is_cancelled() {
            return ToolOutcome::Cancelled;
        }
        let Some(raw_path) = call
            .arguments()
            .get("path")
            .and_then(serde_json::Value::as_str)
        else {
            return ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "file path must be text".into(),
            };
        };
        let raw_path = raw_path.to_owned();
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
        let resolve_root = root.clone();
        let resolve_path = raw_path.clone();
        let path = match tokio::task::spawn_blocking(move || {
            crate::project_file_write::resolve_project_mutation_target(
                &resolve_root,
                &resolve_path,
                true,
            )
        })
        .await
        {
            Ok(Ok(path)) => path,
            Ok(Err(_)) => {
                return ToolOutcome::Error {
                    code: "invalid_path".into(),
                    message: "file path could not be resolved".into(),
                };
            }
            Err(_) => {
                return ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message:
                        "file path resolution did not complete; inspect the target before retrying"
                            .into(),
                };
            }
        };
        let bytes = file_contents.into_bytes();
        crate::project_edit::invalidate_read(self, project, run.owner, run.run, &raw_path);
        match self
            .write_project_file(
                path,
                expected_hash,
                Some(std::io::Cursor::new(bytes)),
                cancellation,
            )
            .await
        {
            Ok(Some(result)) => ToolOutcome::Success {
                content: vec![hull_core::ContentBlock::Text {
                    text: format!("installed {} {}", result.path, result.new_hash),
                }],
            },
            Ok(None) => ToolOutcome::Error {
                code: "write_conflict".into(),
                message: "project file changed before the write could be installed".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Cancelled) => ToolOutcome::Cancelled,
            Err(project_mutation::ProjectMutationWriteError::InvalidPath) => ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path or root is invalid".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::OutcomeUnknown) => {
                ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "the write may have been installed; inspect the file before retrying"
                        .into(),
                }
            }
        }
    }
}
