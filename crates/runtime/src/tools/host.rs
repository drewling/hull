//! Cross-project listing, messaging and Away-decision tools.

use super::{schema, tool_error};
use crate::{NativeSearchContext, PreToolUseSpec, Runtime, RuntimeError, ToolExecutionContext};
use hull_core::{ProjectId, RunId, SeatId, ToolCall, ToolOutcome, ToolSchema};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

pub(crate) const HULL_LEAD_PROMPT: &str = include_str!("../prompts/hull_lead.txt");

#[derive(Serialize)]
struct ProjectEntry {
    id: ProjectId,
    name: String,
    root: std::path::PathBuf,
    lead_seat: Option<String>,
    #[serde(rename = "lead_id")]
    lead: Option<SeatId>,
}

pub(crate) fn tool_schemas() -> Vec<ToolSchema> {
    vec![
        schema(
            "code_mode",
            serde_json::json!({
                "type": "object",
                "description": "Run JavaScript to call available tools by name as tools[\"tool.name\"](arguments). Use text(value) to return selected results. Calls use the same authorization and hooks as direct calls. Ask, complete and answer decisions must be called directly.",
                "properties": {"code": {"type": "string"}},
                "required": ["code"],
                "additionalProperties": false
            }),
        ),
        schema(
            "list_projects",
            serde_json::json!({
                "type": "object",
                "description": "List the user's projects with their IDs, names, folders and lead seat names and IDs.",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        super::away_decision::schema(),
        schema(
            "add_mcp_server",
            serde_json::json!({
                "type": "object",
                "description": "Add and connect an MCP server in a project. Existing servers and other configuration are preserved.",
                "properties": {
                    "project_id": {"type": "string"},
                    "name": {"type": "string"},
                    "server": {"type": "object", "description": "MCP configuration: stdio uses command, args and env; HTTP uses type http, url and headers."}
                },
                "required": ["name", "server"], "additionalProperties": false
            }),
        ),
        schema(
            "remove_mcp_server",
            serde_json::json!({
                "type": "object",
                "description": "Remove and disconnect an MCP server from a project.",
                "properties": {"project_id": {"type": "string"}, "name": {"type": "string"}},
                "required": ["name"], "additionalProperties": false
            }),
        ),
        super::project::seat_listing_schema(),
        super::ToolRegistration::project_shell(ProjectId::new())
            .schema()
            .clone(),
        super::ToolRegistration::project_file_read(ProjectId::new(), std::path::Path::new("."))
            .schema()
            .clone(),
        super::ToolRegistration::project_file_write(ProjectId::new(), std::path::Path::new("."))
            .schema()
            .clone(),
        super::ToolRegistration::project_edit(ProjectId::new(), std::path::Path::new("."))
            .schema()
            .clone(),
        super::ToolRegistration::project_apply_patch(ProjectId::new(), std::path::Path::new("."))
            .schema()
            .clone(),
        super::ToolRegistration::project_grep(ProjectId::new(), std::path::Path::new("."))
            .schema()
            .clone(),
        super::ToolRegistration::project_glob(ProjectId::new(), std::path::Path::new("."))
            .schema()
            .clone(),
        super::project::create_seat_schema(),
        super::project::create_mission_schema(),
        super::project::create_slice_schema(),
        super::project::rename_seat_schema(),
        schema(
            "project.create_pod",
            serde_json::json!({
                "type": "object",
                "description": "Create a pod in a named project, or omit project_id to use the current project.",
                "properties": {
                    "project_id": {"type": "string"},
                    "name": {"type": "string"}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        super::project::active_work_schema(),
        super::project::host_task_result_schema(),
        crate::project_list_dir::schema(),
        super::messaging::tool_schema(),
    ]
}

pub(crate) async fn dispatch(
    runtime: &Runtime,
    context: ToolExecutionContext,
    mut call: ToolCall,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<(ToolCall, ToolOutcome), RuntimeError> {
    let schema = host_schema(runtime, call.name());
    let Some(schema) = schema else {
        let name = call.name();
        let outcome = tool_error("unknown_tool", format!("`{name}` is not a Hull lead tool."));
        return Ok((call, outcome));
    };
    if (matches!(
        call.name(),
        "project.rename_seat" | "web_search" | "web_fetch"
    ) && call.provider_call_id().is_none())
        || !crate::tool_schema::tool_arguments_match(&schema.schema, call.arguments())
    {
        return Ok((
            call,
            tool_error(
                "invalid_tool_arguments",
                "tool arguments are invalid; correct them and try again",
            ),
        ));
    }
    let original = call.clone();
    if let Some(paths) = runtime.hook_paths_for_run(context.run.project()) {
        match runtime
            .run_pre_tool_use_hooks(PreToolUseSpec {
                paths: &paths,
                context: &context.run,
                attempt: context.attempt,
                schema: &schema.schema,
                call: call.clone(),
                cancellation: cancellation.clone(),
            })
            .await
        {
            Ok(Ok(transformed)) => call = transformed,
            Ok(Err(outcome)) => return Ok((call, outcome)),
            Err(RuntimeError::Provider(hull_providers::ProviderError::Cancelled)) => {
                return Ok((call, ToolOutcome::Cancelled));
            }
            Err(error) => return Err(error),
        }
    }
    if cancellation.is_cancelled() {
        return Ok((call, ToolOutcome::Cancelled));
    }
    if let Some(outcome) = validate_hook_input(&original, &call) {
        return Ok((call, outcome));
    }
    let outcome = execute(runtime, context, &call, cancellation, native_search).await;
    Ok((call, outcome))
}

fn validate_hook_input(original: &ToolCall, call: &ToolCall) -> Option<ToolOutcome> {
    if matches!(
        call.name(),
        "project.create_pod"
            | "project.create_seat"
            | "project.create_mission"
            | "project.create_slice"
            | "project.rename_seat"
            | "add_mcp_server"
            | "remove_mcp_server"
    ) && original.arguments().get("project_id") != call.arguments().get("project_id")
    {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change the selected project.",
        ));
    }
    if matches!(call.name(), "add_mcp_server" | "remove_mcp_server")
        && original.arguments().get("name") != call.arguments().get("name")
    {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change the selected server.",
        ));
    }
    if call.name() == "project.rename_seat"
        && original.arguments().get("seat") != call.arguments().get("seat")
    {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change the selected seat.",
        ));
    }
    if call.name() == "answer_decision"
        && original.arguments() != call.arguments()
        && (original.arguments().get("project_id") == Some(&serde_json::Value::Null)
            || call.arguments().get("project_id") == Some(&serde_json::Value::Null))
    {
        return Some(tool_error(
            "unrecorded_hook_input",
            "The transformed answer cannot be verified against the recorded proposal; the question remains open.",
        ));
    }
    None
}

fn host_schema(runtime: &Runtime, name: &str) -> Option<ToolSchema> {
    tool_schemas()
        .into_iter()
        .find(|schema| schema.name == name)
        .or_else(|| (name == "github_skill_install").then(super::skill_install::schema))
        .or_else(|| {
            runtime
                .inner
                .tools
                .get(&(None, name.to_owned()))
                .filter(|tool| {
                    (matches!(name, "project.ask_user" | "todo")
                        && matches!(tool.backend, crate::ToolBackend::Host(_)))
                        || (matches!(name, "web_search" | "web_fetch")
                            && matches!(tool.backend, crate::ToolBackend::BuiltinWeb(_)))
                        || matches!(
                            tool.backend,
                            crate::ToolBackend::Skill {
                                project_root: None,
                                ..
                            }
                        )
                })
                .map(|tool| tool.schema().clone())
        })
}

async fn execute(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> ToolOutcome {
    let _activity = if call.name() == "github_skill_install" {
        None
    } else {
        runtime.inner.tool_activity.begin(
            context.run.run,
            context.attempt,
            call.id(),
            crate::tool_activity::description(call.name()).map(str::to_owned),
        )
    };
    match call.name() {
        "code_mode" => super::code_mode::execute(context, call, cancellation, native_search).await,
        "list_projects" => list_projects(runtime, (context.run.run, context.run.owner)).await,
        "answer_decision" => super::away_decision::answer(runtime, &context, call).await,
        "add_mcp_server" | "remove_mcp_server" => {
            crate::project_mcp_config::manage(runtime, &context, call, cancellation).await
        }
        "project.create_pod"
        | "project.create_seat"
        | "project.create_mission"
        | "project.create_slice"
        | "project.rename_seat" => {
            let target = match call.arguments().get("project_id") {
                Some(value) => serde_json::from_value::<ProjectId>(value.clone()).ok(),
                None => context.run.project(),
            };
            let Some(project) = target else {
                return tool_error(
                    "project_required",
                    "Select a target project using project_id.",
                );
            };
            if runtime.bound_project_root(project).await.is_err() {
                return tool_error(
                    "invalid_project_root",
                    "The registered project root has changed or is unavailable; no tool was run.",
                );
            }
            match call.name() {
                "project.rename_seat" => {
                    crate::team_composition::rename_seat(
                        runtime,
                        project,
                        context.run.owner,
                        context.run.run,
                        context.run.owner,
                        call,
                        cancellation,
                    )
                    .await
                }
                "project.create_seat" => {
                    crate::team_composition::create_seat(
                        runtime,
                        project,
                        context.run.owner,
                        context.run.run,
                        context.run.owner,
                        call,
                        cancellation,
                    )
                    .await
                }
                "project.create_mission" => {
                    crate::team_composition::create_mission(
                        runtime,
                        project,
                        context.run.run,
                        context.run.owner,
                        call,
                        cancellation,
                    )
                    .await
                }
                "project.create_slice" => {
                    crate::team_composition::create_slice(
                        runtime,
                        project,
                        context.run.run,
                        context.run.owner,
                        call,
                        cancellation,
                    )
                    .await
                }
                _ => {
                    crate::team_composition::create_pod(
                        runtime,
                        project,
                        context.run.owner,
                        context.run.run,
                        context.run.owner,
                        call,
                        cancellation,
                    )
                    .await
                }
            }
        }
        "project.list_dir" => {
            crate::project_list_dir::targeted(runtime, context, call, cancellation).await
        }
        "project.list_seats" => {
            crate::team_composition::list_seats_of_project(
                runtime,
                (context.run.run, context.run.owner),
                call,
                cancellation,
            )
            .await
        }
        "project.list_active_work" => {
            crate::team_composition::list_active_work_of_project(
                runtime,
                (context.run.run, context.attempt, context.run.owner),
                call,
                cancellation,
            )
            .await
        }
        "project.read_task_result" => {
            crate::team_composition::read_host_task_result(runtime, &context, call, cancellation)
                .await
        }
        "send_message" => super::messaging::send_message(runtime, context, call).await,
        "github_skill_install" => {
            super::skill_install::dispatch(
                runtime,
                &context.run,
                context.attempt,
                call,
                cancellation,
            )
            .await
        }
        "web_search" | "web_fetch" => {
            let Some(crate::ToolBackend::BuiltinWeb(tool)) = runtime
                .inner
                .tools
                .get(&(None, call.name().to_owned()))
                .map(|registration| &registration.backend)
            else {
                return tool_error("unknown_tool", "Web tool is unavailable.");
            };
            if !tool.validate(&context.run, call) {
                return tool_error(
                    "invalid_tool_arguments",
                    "tool arguments are invalid; correct them and try again",
                );
            }
            tool.invoke_with_native_search(context, call.clone(), cancellation, native_search)
                .await
                .unwrap_or_else(|_| {
                    tool_error(
                        "tool_failed",
                        "tool execution failed; check state before retrying",
                    )
                })
        }
        "project.ask_user" | "todo" => {
            let Some(crate::ToolBackend::Host(tool)) = runtime
                .inner
                .tools
                .get(&(None, call.name().to_owned()))
                .map(|registration| &registration.backend)
            else {
                return tool_error("unknown_tool", "The requested tool is unavailable.");
            };
            tool.invoke(context, call.clone(), cancellation)
                .await
                .unwrap_or_else(|_| tool_error("tool_failed", "Tool execution failed."))
        }
        "skill" => {
            let Some(crate::ToolBackend::Skill {
                project_root: None,
                user_root,
            }) = runtime
                .inner
                .tools
                .get(&(None, "skill".to_owned()))
                .map(|tool| &tool.backend)
            else {
                return tool_error("unknown_tool", "skill is unavailable");
            };
            let name = call
                .arguments()
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            crate::skill_tool::configured(
                runtime,
                (None, None, user_root.clone()),
                name,
                cancellation,
            )
            .await
        }
        name => tool_error("unknown_tool", format!("`{name}` is not a Hull lead tool.")),
    }
}

async fn list_projects(runtime: &Runtime, caller: (RunId, SeatId)) -> ToolOutcome {
    match runtime.project_entries(Some(caller)).await {
        Ok(entries) => match serde_json::to_string(&entries) {
            Ok(text) => crate::tools::tool_success(text),
            Err(_) => tool_error("list_failed", "The project list could not be encoded."),
        },
        Err(_) => tool_error("list_failed", "The project list could not be read."),
    }
}

impl Runtime {
    async fn project_entries(
        &self,
        caller: Option<(RunId, SeatId)>,
    ) -> Result<Vec<ProjectEntry>, RuntimeError> {
        self.store_call(move |store| {
            let mut entries = Vec::new();
            let mut offset = 0;
            loop {
                let page = if let Some((run, owner)) = caller {
                    store.list_project_entries_for_run_owner(run, owner, offset, 500)?
                } else {
                    store.list_project_entries(offset, 500)?
                };
                for entry in page.entries {
                    if entry.project.archived_at.is_some() {
                        continue;
                    }
                    entries.push(ProjectEntry {
                        id: entry.project.id,
                        name: entry.project.name,
                        root: entry.project.root,
                        lead_seat: entry.lead_seat_name,
                        lead: entry.lead_seat,
                    });
                }
                let Some(next) = page.next_offset else {
                    break;
                };
                offset = next;
            }
            Ok(entries)
        })
        .await
    }

    /// The lead seat of the one active project that `to` (`<project name> lead` or
    /// `<project id> lead`) names.
    pub(crate) async fn project_lead_named(
        &self,
        to: &str,
        caller: Option<(RunId, SeatId)>,
    ) -> Result<Option<(ProjectId, SeatId)>, RuntimeError> {
        let to = to.trim();
        let Some(project_ref) = to
            .len()
            .checked_sub(" lead".len())
            .and_then(|end| to.get(..end).zip(to.get(end..)))
            .filter(|(_, suffix)| suffix.eq_ignore_ascii_case(" lead"))
            .map(|(project_ref, _)| project_ref.trim().to_owned())
        else {
            return Ok(None);
        };
        let mut leads = self
            .project_entries(caller)
            .await?
            .into_iter()
            .filter(|entry| {
                entry.name.eq_ignore_ascii_case(&project_ref) || entry.id.to_string() == project_ref
            });
        let (Some(entry), None) = (leads.next(), leads.next()) else {
            return Ok(None);
        };
        if let Some(lead) = entry.lead {
            return Ok(Some((entry.id, lead)));
        }
        let designation = self.project_lead_designation(entry.id).await?;
        let designation = if designation.state == hull_core::ProjectLeadState::Uninitialized {
            self.provision_project_lead(entry.id, caller)
                .await?
                .designation
        } else {
            designation
        };
        Ok(designation.seat.map(|lead| (entry.id, lead)))
    }
}
