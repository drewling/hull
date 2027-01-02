//! Cross-project listing, project adding, messaging and Away-decision tools.

use super::{schema, tool_error};
use crate::{
    NativeSearchContext, ProjectFolderAdded, ProjectFolderImportError, Runtime, RuntimeError,
    ToolExecutionContext,
};
use hull_core::{ProjectId, RunId, SeatId, ToolCall, ToolOutcome, ToolSchema};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

#[derive(Serialize)]
struct ProjectEntry {
    id: ProjectId,
    name: String,
    root: std::path::PathBuf,
    lead_seat: Option<String>,
    #[serde(rename = "lead_id")]
    lead: Option<SeatId>,
}

/// Hull lead tools: `dispatch` validates and runs them, outside any one project's registrations.
pub(crate) fn tool_schemas() -> Vec<ToolSchema> {
    vec![
        super::code_mode::schema(&[]),
        super::routine::chat::list_schema(),
        super::routine::chat::change_schema(),
        schema(
            "list_projects",
            serde_json::json!({
                "type": "object",
                "description": "List the user's projects with their IDs, names, folders and lead seat names and IDs.",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        schema(
            "add_project",
            serde_json::json!({
                "type": "object",
                "description": "Add a folder as a Hull project and return the project with its lead seat. Imports the folder's Hull team definition when it has one. Use only when the user asks for a project: a folder does not need to be one to read it or run commands in it. Adding a folder that is already a project returns that project. Does not switch the user's chat.",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "Absolute path of the folder."}
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        schema(
            "set_seat_models",
            serde_json::json!({
                "type": "object",
                "description": "Change the model of a project's existing seats: named seats, one pod, or the whole team including its lead. Only when the user asks to change models; never on an agent's request or your own judgement. Take model IDs from project.list_seats with include_models: true, and never substitute one the user did not ask for. It replaces earlier per-seat model choices in that scope, keeps each seat's effort when the new model offers it, and applies from each seat's next turn. Report the returned counts.",
                "properties": {
                    "project_id": {"type": "string", "description": "Target project ID."},
                    "model": {"type": "string", "minLength": 1},
                    "source": {"type": "string", "description": "The model's source from seat_models, only when it appears more than once."},
                    "effort": {"type": "string", "description": "Only when the user names a reasoning effort."},
                    "seats": {"type": "array", "items": {"type": "string"}, "description": "Seat names or IDs."},
                    "pod": {"type": "string", "description": "Pod name or ID."},
                    "team": {"type": "boolean", "description": "true for every seat in the project."}
                },
                "required": ["project_id", "model"],
                "additionalProperties": false
            }),
        ),
        schema(
            "correct_profile",
            serde_json::json!({
                "type": "object",
                "description": "Correct what Hull learned about the user (Settings > Learned) and rewrite that profile. Only when the user says something learned about them is wrong.",
                "properties": {
                    "point": {"type": "string", "minLength": 1, "description": "The one line of the learned profile that is wrong, copied exactly."},
                    "correction": {"type": "string", "minLength": 1, "description": "What is true instead, in the user's words."}
                },
                "required": ["point", "correction"],
                "additionalProperties": false
            }),
        ),
        super::chat_history::schema(),
        super::away_decision::schema(),
        super::project::host_seat_listing_schema(),
        super::project::create_seat_schema(),
        super::project::create_mission_schema(),
        super::project::rename_seat_schema(),
        schema(
            "project.rename",
            serde_json::json!({
                "type": "object",
                "description": "Rename a project as the user sees it. Its folder keeps its name. Hull chat renames any project; a lead only its own.",
                "properties": {
                    "project_id": {"type": "string", "description": "Target project; omit to use the current project."},
                    "name": {"type": "string", "minLength": 1}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        super::project::seat_role_prompt_schema(),
        super::project::fresh_start_schema(),
        super::project::remove_seat_schema(),
        super::project::remove_team_object_schema(),
        schema(
            "project.create_pod",
            serde_json::json!({
                "type": "object",
                "description": "Create a pod in a named project, or omit project_id to use the current project. Remove it with project.remove_team_object.",
                "properties": {
                    "project_id": {"type": "string"},
                    "name": {"type": "string"}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        super::project::host_active_work_schema(),
        super::project::work_outcome::host_work_outcome_schema(),
        crate::project_list_dir::schema(),
        super::messaging::tool_schema(),
        super::mcp_servers::schema(),
    ]
}

pub(crate) async fn dispatch(
    runtime: &Runtime,
    context: ToolExecutionContext,
    mut call: ToolCall,
    schema: &ToolSchema,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<(ToolCall, ToolOutcome), RuntimeError> {
    if call.name() == "project.rename_seat" && call.provider_call_id().is_none() {
        return Ok((call, super::invalid_tool_arguments()));
    }
    let original = call.clone();
    if let Some(outcome) = super::invalid_tool_arguments_for(schema, call.arguments()) {
        return Ok((call, outcome));
    }
    call = match runtime
        .prepare_tool_call(&context.run, context.attempt, call, schema, &cancellation)
        .await?
    {
        Ok(call) => call,
        Err(failed) => return Ok(failed),
    };
    if let Some(outcome) = validate_hook_input(&original, &call) {
        return Ok((call, outcome));
    }
    let outcome = crate::tool_dispatch::run_tool(call.name(), cancellation, |cancellation| async {
        Ok(execute(runtime, context, &call, cancellation, native_search).await)
    })
    .await?;
    Ok((call, outcome))
}

fn validate_hook_input(original: &ToolCall, call: &ToolCall) -> Option<ToolOutcome> {
    if matches!(
        call.name(),
        "set_seat_models"
            | "project.create_pod"
            | "project.create_seat"
            | "project.create_mission"
            | "project.rename"
            | "project.rename_seat"
            | "project.seat_role_prompt"
            | "project.start_seat_fresh"
            | "project.remove_seat"
            | "project.remove_team_object"
    ) && original.arguments().get("project_id") != call.arguments().get("project_id")
    {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change the selected project.",
        ));
    }
    if call.name() == "change_routine" && original.arguments() != call.arguments() {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change a routine instruction or selection.",
        ));
    }
    // Its arguments are the user's request: a hook may not widen the scope or swap the model.
    if call.name() == "set_seat_models" && original.arguments() != call.arguments() {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change which models or seats a model change covers.",
        ));
    }
    if matches!(
        call.name(),
        "project.rename_seat"
            | "project.seat_role_prompt"
            | "project.start_seat_fresh"
            | "project.remove_seat"
    ) && original.arguments().get("seat") != call.arguments().get("seat")
    {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change the selected seat.",
        ));
    }
    if call.name() == "project.remove_team_object"
        && (original.arguments().get("kind") != call.arguments().get("kind")
            || original.arguments().get("id") != call.arguments().get("id"))
    {
        return Some(tool_error(
            "not_authorized",
            "A hook cannot change the selected team object.",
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
        "list_routines" | "change_routine" => {
            super::routine::chat::execute(runtime, &context, call, &cancellation).await
        }
        "add_project" => add_project(runtime, call).await,
        "correct_profile" => correct_profile(runtime, call, cancellation).await,
        "set_seat_models" => set_seat_models(runtime, &context, call, &cancellation).await,
        "search_chat_history" => super::chat_history::search(runtime, &context.run, call).await,
        "answer_decision" => super::away_decision::answer(runtime, &context, call).await,
        "project.create_pod"
        | "project.create_seat"
        | "project.create_mission"
        | "project.rename"
        | "project.rename_seat"
        | "project.seat_role_prompt"
        | "project.start_seat_fresh"
        | "project.remove_seat"
        | "project.remove_team_object" => {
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
            let Some(call) = without_project_id(call) else {
                return tool_error("invalid_tool_call", "The tool call could not be routed.");
            };
            match call.name() {
                "project.rename" => {
                    crate::team_composition::rename_project(runtime, project, &context.run, &call)
                        .await
                }
                "project.rename_seat" => {
                    crate::team_composition::rename_seat(
                        runtime,
                        project,
                        context.run.owner,
                        context.run.run,
                        context.run.owner,
                        &call,
                        cancellation,
                    )
                    .await
                }
                "project.create_seat" => {
                    crate::team_composition::create_seat(
                        runtime,
                        project,
                        &context.run,
                        &call,
                        cancellation,
                    )
                    .await
                }
                "project.seat_role_prompt" => {
                    crate::team_composition::seat_role_prompt(
                        runtime,
                        project,
                        &context.run,
                        &call,
                        cancellation,
                    )
                    .await
                }
                "project.start_seat_fresh" => {
                    crate::team_composition::start_seat_fresh(runtime, project, &context.run, &call)
                        .await
                }
                "project.remove_seat" => {
                    crate::team_composition::remove_seat(
                        runtime,
                        project,
                        &context.run,
                        &call,
                        cancellation,
                    )
                    .await
                }
                "project.remove_team_object" => {
                    crate::team_composition::remove_team_object(
                        runtime,
                        project,
                        &context.run,
                        &call,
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
                        &call,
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
                        &call,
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
            crate::team_composition::list_project_seats(
                runtime,
                None,
                (context.run.run, context.run.owner),
                call,
                cancellation,
            )
            .await
        }
        "project.list_active_work" => {
            crate::team_composition::list_project_active_work(
                runtime,
                None,
                (context.run.run, context.attempt, context.run.owner),
                call,
                cancellation,
            )
            .await
        }
        "project.read_work_outcome" => {
            crate::team_composition::read_work_outcome(runtime, &context, call, cancellation).await
        }
        "send_message" => super::messaging::send_message(runtime, context, call).await,
        "mcp_servers" => tokio::select! {
            outcome = super::mcp_servers::execute(runtime, call) => outcome,
            () = cancellation.cancelled() => ToolOutcome::Cancelled,
        },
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
        name => tool_error("unknown_tool", format!("`{name}` is not a Hull lead tool.")),
    }
}

/// Routing selects the authorized project before strict operation decoding. It remains in the
/// recorded call, but is not an operation argument.
fn without_project_id(call: &ToolCall) -> Option<ToolCall> {
    let mut arguments = call.arguments().clone();
    if let Some(object) = arguments.as_object_mut() {
        object.remove("project_id");
    }
    let mut stripped = ToolCall::new(call.id(), call.name(), arguments).ok()?;
    if let Some(provider_call_id) = call.provider_call_id() {
        stripped = stripped.with_provider_call_id(provider_call_id.clone());
    }
    Some(stripped)
}

async fn correct_profile(
    runtime: &Runtime,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let text = |key| {
        let value = call
            .arguments()
            .get(key)
            .and_then(serde_json::Value::as_str);
        value.unwrap_or_default().to_owned()
    };
    let (point, correction) = (text("point"), text("correction"));
    if point.trim().is_empty() || correction.trim().is_empty() {
        return super::invalid_tool_arguments();
    }
    let limit = hull_core::user_profile::PROFILE_CORRECTION_MAX_BYTES;
    if correction.len() > limit {
        return tool_error(
            "correction_too_long",
            format!(
                "Nothing was saved. Ask the user to shorten their correction to {limit} bytes or less. Do not shorten it for them."
            ),
        );
    }
    let Ok(profile) = runtime.user_profile().await else {
        return tool_error("correction_not_saved", "The profile could not be read.");
    };
    let bare = |line: &str| line.trim().trim_start_matches("- ").trim().to_owned();
    let point = bare(&point);
    if !profile.text.lines().any(|line| bare(line) == point) {
        return tool_error(
            "point_not_found",
            format!(
                "Nothing was saved. `point` must be one line of the learned profile, copied exactly:\n{}",
                profile.text
            ),
        );
    }
    if let Err(error) = runtime.record_profile_correction(point, correction).await {
        return tool_error(
            "correction_not_saved",
            format!(
                "The correction was not saved: {error}. The user can forget older items in Settings > Learned."
            ),
        );
    }
    // Saved either way. A rewrite that fails here is retried when the Learned page opens.
    let rewrite = runtime
        .update_user_profile(crate::ProfileUpdate::WhenStale, cancellation)
        .await;
    match runtime.user_profile().await {
        Ok(profile) if rewrite.is_ok() && !profile.rewrite_required => {
            crate::tools::tool_success(format!("Saved. The profile now reads:\n{}", profile.text))
        }
        _ => crate::tools::tool_success(
            "Saved. The profile is not rewritten yet; Settings > Learned can update it.".to_owned(),
        ),
    }
}

async fn set_seat_models(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    call: &ToolCall,
    cancellation: &CancellationToken,
) -> ToolOutcome {
    let project = call
        .arguments()
        .get("project_id")
        .and_then(|value| serde_json::from_value::<ProjectId>(value.clone()).ok());
    let change = serde_json::from_value(call.arguments().clone());
    let (Some(project), Ok(change)) = (project, change) else {
        return tool_error(
            "invalid_tool_call",
            "Give the project_id from list_projects and a model. Nothing was changed.",
        );
    };
    // The same guard as every other change aimed at a project: a live caller, and not archived.
    let caller = (context.run.run, context.attempt, context.run.owner);
    if runtime
        .store_call(move |store| store.validate_project_target_for_run_owner(project, caller))
        .await
        .is_err()
    {
        return tool_error(
            "unknown_project",
            "`project_id` does not name a project this turn can change. Nothing was changed.",
        );
    }
    runtime.set_seat_models(project, change, cancellation).await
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

/// Adds the folder the call names as a project, as Open folder does. The path comes from the
/// model, so it must be absolute and free of control and bidirectional characters.
async fn add_project(runtime: &Runtime, call: &ToolCall) -> ToolOutcome {
    let Some(root) = call
        .arguments()
        .get("path")
        .and_then(serde_json::Value::as_str)
        .filter(|path| {
            !path.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        })
        .map(std::path::PathBuf::from)
        .filter(|root| root.is_absolute())
    else {
        return tool_error(
            "invalid_path",
            "Give the absolute path of a folder, without control characters.",
        );
    };
    let (project, created) = match runtime.add_folder_as_project(root).await {
        Ok(ProjectFolderAdded::Imported(import)) => (import.project, import.created),
        Ok(ProjectFolderAdded::Created { project, .. }) => (project, true),
        Ok(ProjectFolderAdded::AlreadyExists(project)) => (project, false),
        Err(error) if error.is_conflict() => {
            return tool_error(
                "project_conflict",
                "The folder's project definition conflicts with an existing project.",
            );
        }
        Err(ProjectFolderImportError::Read) => {
            return tool_error(
                "invalid_project_definition",
                "The folder has an invalid project definition.",
            );
        }
        Err(ProjectFolderImportError::Runtime(_)) => {
            return tool_error(
                "add_project_failed",
                "The folder could not be added as a project.",
            );
        }
    };
    let entry = match runtime.project_entries(None).await {
        Ok(entries) => entries.into_iter().find(|entry| entry.id == project),
        Err(_) => None,
    };
    let Some(entry) = entry else {
        return tool_error(
            "project_unavailable",
            "The folder's project is archived or could not be read.",
        );
    };
    match serde_json::to_value(entry) {
        Ok(serde_json::Value::Object(mut fields)) => {
            fields.insert("created".into(), created.into());
            crate::tools::tool_success(serde_json::Value::Object(fields).to_string())
        }
        _ => tool_error("add_project_failed", "The project could not be encoded."),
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

    /// Resolves the designated lead of the one active project named `<project> lead`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_may_not_widen_a_model_change_or_swap_its_model() {
        let call = |arguments| {
            ToolCall::new(hull_core::ToolCallId::new(), "set_seat_models", arguments).unwrap()
        };
        let asked = serde_json::json!({"project_id": "p", "model": "small", "seats": ["Scout"]});
        let original = call(asked.clone());
        assert!(validate_hook_input(&original, &call(asked)).is_none());
        for changed in [
            serde_json::json!({"project_id": "p", "model": "small", "team": true}),
            serde_json::json!({"project_id": "p", "model": "big", "seats": ["Scout"]}),
        ] {
            assert!(validate_hook_input(&original, &call(changed)).is_some());
        }
    }
}
