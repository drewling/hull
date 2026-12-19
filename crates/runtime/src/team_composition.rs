use crate::runtime_error::RuntimeStoreFailure;
use crate::seat_checkout::{CheckoutKind, Git};
use crate::tools::{tool_error, tool_success as success};
use crate::{
    Actor, CreateMissionInput, CreatePodInput, CreateSliceInput, PodId, ProjectId, RenamePodInput,
    RenameSeatInput, RunId, Runtime, RuntimeError, SeatId, SetSeatPodInput, ToolCall, ToolOutcome,
};
use hull_core::RunContext;
use hull_core::TeamObject;
use hull_core::{MissionId, ProjectRelativePath, Scope, SliceId};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

const PROJECT_SEAT_LOOKUP_LIMIT: usize = 500;

mod reads;
pub(crate) mod seat_route;
mod task_result;
mod work_outcome;
pub(crate) use reads::MissionListTool;
pub(super) use reads::{
    list_active_work_of_project, list_project_active_work, list_project_seats,
    list_seats_of_project, seat_model_and_effort,
};
pub(super) use task_result::{read_host_task_result, read_project_task_result};
pub(super) use work_outcome::read_project_work_outcome;

pub(super) async fn list_retained_worktrees(
    context: &crate::ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        project_id: Option<ProjectId>,
    }
    let Ok(args) = serde_json::from_value::<Arguments>(call.arguments().clone()) else {
        return crate::tools::invalid_tool_arguments();
    };
    let Some(project) = args.project_id.or(context.run.project()) else {
        return tool_error("invalid_arguments", "Pass a project_id from list_projects.");
    };
    let runtime = &context.runtime;
    let caller = (context.run.run, context.attempt, context.run.owner);
    let active = match runtime
        .store_call(move |store| store.project_seat_checkouts(project, caller))
        .await
    {
        Ok(active) => active,
        Err(_) => return tool_error("project_unavailable", "The target project is unavailable."),
    };
    let Some(data_dir) = runtime.inner.data_dir.as_deref() else {
        return tool_error(
            "worktree_unavailable",
            "Hull has no data folder to inspect its worktrees.",
        );
    };
    let (git, root) = match seat_git(runtime, project, &context.run).await {
        Ok(git) => git,
        Err(outcome) => return outcome,
    };
    let owned = data_dir.join("worktrees").join(project.to_string());
    match git
        .list_worktrees(&root, &owned, &active, &cancellation)
        .await
    {
        _ if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        Ok(worktrees) => success(serde_json::json!({"worktrees": worktrees}).to_string()),
        Err(error) => tool_error("worktree_unavailable", error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMissionArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    name: String,
    goal: Option<String>,
    done_condition: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSliceArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    mission_id: MissionId,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSeatArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    name: String,
    icon: Option<String>,
    role_prompt: Option<String>,
    instructions: Option<String>,
    instructions_path: Option<String>,
    pod: Option<PodId>,
    model: Option<String>,
    source: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    checkout: crate::seat_checkout::CheckoutKind,
}

pub(super) async fn create_mission(
    runtime: &Runtime,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<CreateMissionArguments>(call.arguments().clone())
    else {
        return invalid_mission_command("mission creation requires a nonempty name");
    };
    if arguments.name.trim().is_empty() {
        return invalid_mission_command("mission creation requires a nonempty name");
    }
    if arguments
        .goal
        .as_ref()
        .is_some_and(|value| value.trim().is_empty())
        || arguments
            .done_condition
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
    {
        return invalid_mission_command(
            "mission goal and done condition must be nonempty when provided",
        );
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let mission = MissionId::from_uuid(call.id().as_uuid());
    let input = CreateMissionInput {
        project,
        mission,
        name: arguments.name,
        goal: arguments.goal,
        done_condition: arguments.done_condition,
    };
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.create_mission_for_run_owner(input, run, owner)
        })
        .await
    {
        Ok(_) => success(format!("Created mission {mission}.")),
        Err(error) => mission_command_failure(error),
    }
}

pub(super) async fn create_slice(
    runtime: &Runtime,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<CreateSliceArguments>(call.arguments().clone())
    else {
        return invalid_slice_arguments();
    };
    if arguments.name.trim().is_empty() {
        return invalid_slice_arguments();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(parent) = Scope::new(project, Some(arguments.mission_id), None) else {
        return invalid_slice_arguments();
    };
    let slice = SliceId::from_uuid(call.id().as_uuid());
    let input = CreateSliceInput {
        parent,
        slice,
        name: arguments.name,
    };
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.create_slice_for_run_owner(input, run, owner)
        })
        .await
    {
        Ok(_) => success(format!("Created slice {slice}.")),
        Err(error) => slice_command_failure(error),
    }
}

pub(super) async fn create_seat(
    runtime: &Runtime,
    project: ProjectId,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let (creator, run, owner) = (
        (context.project(), context.owner),
        context.run,
        context.owner,
    );
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let arguments = match parse_create_seat_arguments(call.arguments()) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    if arguments.name.trim().is_empty()
        || arguments
            .icon
            .as_ref()
            .is_some_and(|icon| !hull_core::SEAT_ICON_NAMES.contains(&icon.as_str()))
        || arguments.role_prompt.as_ref().is_some_and(|prompt| {
            prompt.trim().is_empty() || prompt.len() > hull_core::MAX_SEAT_ROLE_PROMPT_BYTES
        })
    {
        return invalid_seat_arguments();
    }

    let project_root = match project_root_for_seat_creation(
        runtime,
        project,
        arguments.pod.as_ref(),
        arguments.instructions_path.is_some(),
        context,
    )
    .await
    {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let instructions = match resolve_seat_instructions(
        arguments.instructions,
        arguments.instructions_path,
        project_root,
    )
    .await
    {
        Ok(instructions) => instructions,
        Err(outcome) => return outcome,
    };
    let source = |chosen: bool, default| if chosen { "you chose it" } else { default };
    let model_source = source(arguments.model.is_some(), "same as yours");
    let effort_source = source(arguments.effort.is_some(), "Hull's default");
    let has_role = arguments.role_prompt.is_some();
    let initial_model = match runtime
        .new_seat_route(creator, arguments.model, arguments.source, arguments.effort)
        .await
    {
        Ok(route) => route,
        Err(outcome) => return outcome,
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }

    let seat = SeatId::from_uuid(call.id().as_uuid());
    let checkout = match arguments.checkout {
        CheckoutKind::Shared => None,
        CheckoutKind::Worktree => {
            match seat_worktree(
                runtime,
                project,
                (seat, &arguments.name),
                context,
                &cancellation,
            )
            .await
            {
                Ok(checkout) => Some(checkout),
                Err(outcome) => return outcome,
            }
        }
    };
    let name = arguments.name.clone();
    let model = runtime.route_registry_snapshot().map_or_else(
        |_| (None, None),
        |registry| reads::seat_model_and_effort(&registry, initial_model.as_ref()),
    );
    let worktree = checkout.clone().flatten();
    let created = runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.create_seat_for_run(
                hull_core::CreateSeatInput {
                    project,
                    seat,
                    name: arguments.name,
                    role: "worker".into(),
                    icon: arguments.icon,
                    role_prompt: arguments.role_prompt,
                    actor: Actor::Seat(creator.1),
                    initial_model,
                    checkout: worktree,
                    first_brief: Some(instructions),
                },
                arguments.pod,
                (run, owner),
            )
        })
        .await;
    if let Err(error) = created {
        if let Some(Some(worktree)) = &checkout
            && let Ok((git, root)) = seat_git(runtime, project, context).await
        {
            let removed = git.remove_worktree(&root, worktree, &cancellation).await;
            tracing::warn!(%removed, "seat creation failed after its worktree was created");
        }
        return team_failure(error, "seat_creation_failed");
    }

    let checkout = match checkout {
        None => String::new(),
        Some(None) => " The project folder is not in a Git repository, so the seat works in the project folder.".to_owned(),
        Some(Some(worktree)) => format!(
            " It works in its own Git worktree at {} on a detached HEAD at the project's current commit; uncommitted changes in the project folder are not in it. Whoever works there creates a branch when it needs one.",
            worktree.display()
        ),
    };
    let role = if has_role {
        " Its role_prompt is saved and applies to every task."
    } else {
        " It has NO role_prompt: after the first task it keeps no standing instructions. If it will get more than one task, save how it should always work with project.seat_role_prompt."
    };
    let model = match model {
        (Some(model), Some(effort)) => {
            format!(" Model: {model} ({model_source}). Effort: {effort} ({effort_source}).")
        }
        (Some(model), None) => {
            format!(" Model: {model} ({model_source}). Effort: the model's own.")
        }
        _ => " Model: none selected yet.".to_owned(),
    };
    let unguided = reads::seats_without_role_prompt(runtime, project)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|(id, _)| *id != seat)
        .map(|(id, name)| format!("{name} ({id})"))
        .collect::<Vec<_>>();
    let unguided = if unguided.is_empty() {
        String::new()
    } else {
        format!(
            " Existing seats with no role_prompt: {}. Give each one that keeps working here lasting instructions with project.seat_role_prompt.",
            unguided.join(", ")
        )
    };
    success(format!(
        "Created seat {name} ({seat}). No work was started. Its brief goes with its first task only. Use send_message to assign work.{role}{model}{checkout}{unguided}"
    ))
}

/// Git for a seat's worktree, and the project folder it belongs to.
async fn seat_git<'a>(
    runtime: &'a Runtime,
    project: ProjectId,
    context: &'a RunContext,
) -> Result<(Git<'a>, std::path::PathBuf), ToolOutcome> {
    let Some(environment) = runtime.inner.shell_environment.as_ref() else {
        return Err(tool_error(
            "shell_environment_unavailable",
            "Login shell environment is unavailable, so Git cannot run.",
        ));
    };
    let root = runtime
        .store_call(move |store| store.project_root(project))
        .await
        .map_err(|error| tool_error("project_root_unavailable", error.to_string()))?;
    Ok((
        Git {
            environment: environment.values(),
            context,
        },
        root,
    ))
}

/// Creates a new seat's Git worktree. `None` when the project folder is not in a Git repository.
async fn seat_worktree(
    runtime: &Runtime,
    project: ProjectId,
    seat: (SeatId, &str),
    context: &RunContext,
    cancellation: &CancellationToken,
) -> Result<Option<std::path::PathBuf>, ToolOutcome> {
    let Some(data_dir) = runtime.inner.data_dir.as_deref() else {
        return Err(tool_error(
            "worktree_unavailable",
            "Hull has no data folder to hold the seat's worktree.",
        ));
    };
    let (git, root) = seat_git(runtime, project, context).await?;
    git.create_worktree(&root, data_dir, (project, seat.0, seat.1), cancellation)
        .await
        .map_err(|error| {
            tool_error(
                "worktree_failed",
                format!("Git could not create the seat's worktree: {error}"),
            )
        })
}

async fn project_root_for_seat_creation(
    runtime: &Runtime,
    project: ProjectId,
    pod: Option<&PodId>,
    instructions_path: bool,
    context: &RunContext,
) -> Result<Option<(hull_core::ProjectFolders, std::path::PathBuf)>, ToolOutcome> {
    if pod.is_none() && !instructions_path {
        return Ok(None);
    }
    let Some(roster) = runtime
        .project_roster_internal(project, PROJECT_SEAT_LOOKUP_LIMIT)
        .await
        .ok()
        .filter(|roster| roster.project.id == project)
    else {
        return Err(tool_error(
            "project_roster_unavailable",
            "the current project roster is unavailable",
        ));
    };
    if let Some(pod) = pod
        && !roster.pods.iter().any(|row| row.id == *pod)
    {
        return Err(tool_error(
            "invalid_team_command",
            "the requested pod was not found in this project",
        ));
    }
    if instructions_path && context.project() == Some(project) {
        let (folders, folder) = runtime
            .resolved_seat_working_directory(project, context.owner)
            .await
            .map_err(|_| {
                tool_error(
                    "working_folder_unavailable",
                    "the current working folder is unavailable",
                )
            })?;
        return Ok(Some((folders, folder)));
    }
    let folders = runtime.project_folders(project).await.map_err(|_| {
        tool_error(
            "project_root_unavailable",
            "the current project folders are unavailable",
        )
    })?;
    Ok(Some((folders, roster.project.root)))
}

async fn resolve_seat_instructions(
    instructions: Option<String>,
    instructions_path: Option<String>,
    project_root: Option<(hull_core::ProjectFolders, std::path::PathBuf)>,
) -> Result<String, ToolOutcome> {
    let instructions = match (instructions, instructions_path) {
        (Some(instructions), None) => instructions,
        (None, Some(path)) => {
            let Ok(relative) = ProjectRelativePath::new(path) else {
                return Err(invalid_seat_arguments());
            };
            let Some((folders, mut root)) = project_root else {
                return Err(tool_error(
                    "project_root_unavailable",
                    "the current project root is unavailable for seat instructions",
                ));
            };
            let relative = if let Some((folder, rest)) =
                folders.named(std::path::Path::new(relative.as_str()))
            {
                root = folder.root.clone();
                let Some(rest) = rest.to_str() else {
                    return Err(invalid_seat_arguments());
                };
                let Ok(relative) = ProjectRelativePath::new(rest) else {
                    return Err(invalid_seat_arguments());
                };
                relative
            } else {
                relative
            };
            match tokio::task::spawn_blocking(move || {
                crate::project_file_read::read_project_text(&root, &relative)
            })
            .await
            {
                Ok(Ok(instructions)) => instructions,
                Ok(Err(_)) | Err(_) => {
                    return Err(tool_error(
                        "seat_instructions_unavailable",
                        "seat instructions could not be read from the current project",
                    ));
                }
            }
        }
        (None, None) => {
            return Err(tool_error(
                "invalid_seat_command",
                "provide exactly one nonempty `instructions` or `instructions_path`",
            ));
        }
        (Some(_), Some(_)) => {
            return Err(tool_error(
                "invalid_seat_command",
                "provide `instructions` or `instructions_path`, not both",
            ));
        }
    };
    if instructions.trim().is_empty() || instructions.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(tool_error(
            "invalid_seat_command",
            "`instructions` must be nonempty and fit within the project file limit",
        ));
    }
    Ok(instructions)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSeatPodArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    seat: SeatId,
    pod: Option<PodId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenamePodArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    pod: PodId,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveSeatArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    seat: SeatId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameSeatArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    seat: SeatId,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeatRolePromptArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    seat: SeatId,
    role_prompt: Option<String>,
}

/// Saves a seat's lasting role when one is given, then reports what is stored.
pub(super) async fn seat_role_prompt(
    runtime: &Runtime,
    project: ProjectId,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<SeatRolePromptArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let (seat, run_owner) = (arguments.seat, (context.run, context.owner));
    if let Some(text) = arguments.role_prompt {
        let role_prompt = (!text.is_empty()).then_some(text);
        if let Err(error) = runtime
            .store_change_with_team_definition(project, Some(project), None, move |store| {
                store.set_seat_role_prompt(project, seat, role_prompt, Some(run_owner))
            })
            .await
        {
            return command_failure(error);
        }
    }
    match runtime
        .store_call(move |store| store.seat_role_prompt(Some(project), seat))
        .await
    {
        Ok(role_prompt) => success(
            serde_json::json!({"seat": seat, "role_prompt": role_prompt, "applies": "from the seat's next turn"})
                .to_string(),
        ),
        Err(error) => command_failure(error),
    }
}

/// Saves a request for a seat to start its next separate task without its earlier conversation.
pub(super) async fn start_seat_fresh(
    runtime: &Runtime,
    project: ProjectId,
    context: &RunContext,
    call: &ToolCall,
) -> ToolOutcome {
    #[derive(Deserialize)]
    struct Arguments {
        seat: Option<SeatId>,
        reason: String,
    }
    let Ok(arguments) = serde_json::from_value::<Arguments>(call.arguments().clone()) else {
        return invalid_arguments();
    };
    let reason = hull_core::work::work_title(&arguments.reason);
    if reason.is_empty() {
        return invalid_arguments();
    }
    let (caller, run) = (context.owner, context.run);
    let hull = runtime.hull_seat_id();
    let seat = arguments.seat.unwrap_or(caller);
    if seat == hull {
        return tool_error(
            "seat_required",
            "Name a project seat. The user clears Hull chat with /clear.",
        );
    }
    if seat != caller && caller != hull {
        match runtime.project_lead_designation(project).await {
            Ok(lead) if lead.seat == Some(caller) => {}
            Ok(_) => {
                return tool_error(
                    "not_authorized",
                    "Only the project lead or Hull chat can ask for another seat. Omit seat to ask for yourself.",
                );
            }
            Err(error) => return command_failure(error),
        }
    }
    match runtime
        .store_change(Some(project), None, move |store| {
            store.request_chat_reset(project, seat, (run, caller), &reason)
        })
        .await
    {
        Ok(()) => success(
            serde_json::json!({"seat": seat, "applies": "when its next separate task starts; current work continues unchanged"})
                .to_string(),
        ),
        Err(error) => command_failure(error),
    }
}

pub(super) async fn create_pod(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let pod = PodId::from_uuid(call.id().as_uuid());
    let Some(name) = call
        .arguments()
        .get("name")
        .and_then(serde_json::Value::as_str)
    else {
        return invalid_arguments();
    };
    let name = name.to_owned();
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.create_pod_for_run_owner(
                CreatePodInput {
                    project,
                    pod,
                    name,
                    actor: Actor::Seat(actor),
                },
                run,
                owner,
            )
        })
        .await
    {
        Ok(_) => success(format!("Created pod {pod}.")),
        Err(error) => command_failure(error),
    }
}

pub(super) async fn set_seat_pod(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<SetSeatPodArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let assignment = arguments
        .pod
        .map_or_else(|| "Ungrouped".to_owned(), |pod| pod.to_string());
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.set_seat_pod_for_run_owner(
                SetSeatPodInput {
                    project,
                    seat: arguments.seat,
                    pod: arguments.pod,
                    actor: Actor::Seat(actor),
                },
                run,
                owner,
            )
        })
        .await
    {
        Ok(_) => success(format!("Seat {} is now in {assignment}.", arguments.seat)),
        Err(error) => command_failure(error),
    }
}

pub(super) async fn rename_pod(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<RenamePodArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let pod = arguments.pod;
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.rename_pod_for_run_owner(
                RenamePodInput {
                    project,
                    pod,
                    name: arguments.name,
                    actor: Actor::Seat(actor),
                },
                run,
                owner,
            )
        })
        .await
    {
        Ok(_) => success(format!("Renamed pod {pod}.")),
        Err(error) => command_failure(error),
    }
}

/// Hull chat renames any project; a lead only the one it leads. The folder keeps its name.
pub(super) async fn rename_project(
    runtime: &Runtime,
    project: ProjectId,
    context: &RunContext,
    call: &ToolCall,
) -> ToolOutcome {
    if context.project().is_some() {
        let lead = runtime
            .project_lead_designation(project)
            .await
            .ok()
            .and_then(|designation| designation.seat);
        if context.project() != Some(project) || lead != Some(context.owner) {
            return tool_error(
                "not_authorized",
                "Only Hull chat or this project's lead can rename it; ask the lead.",
            );
        }
    }
    let Some(name) = call
        .arguments()
        .get("name")
        .and_then(serde_json::Value::as_str)
    else {
        return invalid_arguments();
    };
    let new_name = name.to_owned();
    match runtime
        .store_change_with_team_definition(project, None, None, move |store| {
            store.rename_project(project, &new_name)
        })
        .await
    {
        Ok(()) => success(format!("Renamed the project to {}.", name.trim())),
        Err(error) => command_failure(error),
    }
}

pub(super) async fn rename_seat(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<RenameSeatArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let seat = arguments.seat;
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.rename_seat_for_run_owner(
                RenameSeatInput {
                    project,
                    seat,
                    name: arguments.name,
                    actor: Actor::Seat(actor),
                },
                run,
                owner,
            )
        })
        .await
    {
        Ok(_) => success(format!("Renamed seat {seat}.")),
        Err(error) => command_failure(error),
    }
}

pub(super) async fn remove_seat(
    runtime: &Runtime,
    project: ProjectId,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let (run, owner) = (context.run, context.owner);
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<RemoveSeatArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let seat = arguments.seat;
    let host = runtime.clone();
    let checkout = runtime
        .store_call(move |store| store.seat_working_directory(project, seat))
        .await
        .map(|folder| folder.checkout);
    if let Err(error) = runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.remove_seat_for_run_owner(project, seat, run, owner, || {
                host.background_run(project, Some(seat)).is_some()
            })
        })
        .await
    {
        return command_failure(error);
    }
    let removed = format!(
        "Removed seat {seat}. Its pending work was cancelled and its queued messages were dropped."
    );
    let worktree = match checkout {
        Ok(Some(worktree)) => worktree,
        Ok(None) => return success(removed),
        Err(error) => {
            return success(format!(
                "{removed} Its checkout could not be read, so any worktree was kept: {error}"
            ));
        }
    };
    let cleanup = match seat_git(runtime, project, context).await {
        Ok((git, root)) => git.remove_worktree(&root, &worktree, &cancellation).await,
        Err(_) => format!(
            "Its worktree at {} was kept because Git could not run.",
            worktree.display()
        ),
    };
    success(format!("{removed} {cleanup}"))
}

pub(super) async fn remove_team_object(
    runtime: &Runtime,
    project: ProjectId,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        #[serde(rename = "project_id")]
        _project_id: Option<ProjectId>,
        kind: String,
        id: String,
    }

    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<Arguments>(call.arguments().clone()) else {
        return invalid_arguments();
    };
    let id = serde_json::Value::String(arguments.id.clone());
    let object = match arguments.kind.as_str() {
        "pod" => serde_json::from_value(id).map(TeamObject::Pod).ok(),
        "mission" => serde_json::from_value(id).map(TeamObject::Mission).ok(),
        "slice" => serde_json::from_value(id).map(TeamObject::Slice).ok(),
        _ => None,
    };
    let Some(object) = object else {
        return tool_error(
            "invalid_team_command",
            "pass kind as pod, mission or slice and its ID, not its name",
        );
    };
    let (run, owner) = (context.run, context.owner);
    match runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            store.remove_team_object(project, object, run, owner)
        })
        .await
    {
        Ok(hull_store::TeamObjectRemoval::Deleted) => {
            success(format!("Removed {} {}.", arguments.kind, arguments.id))
        }
        Ok(hull_store::TeamObjectRemoval::Retired) => success(format!(
            "Retired {} {}. Work and decision history is preserved.",
            arguments.kind, arguments.id
        )),
        Err(RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::ObjectInUse(usage),
        )))) => {
            let referenced: Vec<String> = [
                (usage.seats, "seat"),
                (usage.slices, "slice"),
                (usage.tasks, "active task"),
                (usage.routines, "routine"),
                (usage.decisions, "open decision"),
            ]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, noun)| format!("{count} {noun}(s)"))
            .collect();
            let action = if usage.seats > 0 {
                "Move the seats to another pod or Ungrouped first."
            } else {
                "Finish active work, resolve open decisions, have the target cancel linked routines and remove slices before their mission."
            };
            tool_error(
                "team_object_in_use",
                format!(
                    "the {} is still referenced by {}; nothing was removed. {action}",
                    arguments.kind,
                    referenced.join(", ")
                ),
            )
        }
        Err(RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Work(
            hull_store::WorkErrorKind::MissionNotFound | hull_store::WorkErrorKind::SliceNotFound,
        )))) => tool_error(
            "team_object_not_found",
            format!(
                "the {} was not found in this project; use an ID from project.list_missions",
                arguments.kind
            ),
        ),
        Err(error) => command_failure(error),
    }
}

fn invalid_arguments() -> ToolOutcome {
    tool_error("invalid_team_command", "pod command arguments are invalid")
}

fn parse_create_seat_arguments(
    arguments: &serde_json::Value,
) -> Result<CreateSeatArguments, ToolOutcome> {
    if arguments
        .as_object()
        .is_some_and(|object| !object.contains_key("name"))
    {
        return Err(tool_error(
            "invalid_seat_command",
            "seat creation is missing the required `name` field",
        ));
    }
    serde_json::from_value(arguments.clone()).map_err(|_| {
        match arguments.get("pod") {
            Some(pod) if !pod.is_null() && serde_json::from_value::<PodId>(pod.clone()).is_err() => {
                tool_error(
                    "invalid_seat_command",
                    "`pod` must be the pod ID returned by project.create_pod or listed in the project roster, not the pod name",
                )
            }
            _ => invalid_seat_arguments(),
        }
    })
}

fn invalid_seat_arguments() -> ToolOutcome {
    tool_error(
        "invalid_seat_command",
        "seat creation requires a nonempty name, a supported icon and nonempty role prompt when provided, and exactly one nonempty instruction source within the project file limit",
    )
}

fn command_failure(error: RuntimeError) -> ToolOutcome {
    team_failure(error, "team_command_failed")
}

fn team_failure(error: RuntimeError, fallback: &str) -> ToolOutcome {
    match error {
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::SeatNameTaken(existing),
        ))) => tool_error(
            "seat_name_taken",
            format!(
                "seat {existing} already has this name (names ignore case); choose a different name or work with that seat"
            ),
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::SeatRunning,
        ))) => tool_error(
            "seat_running",
            "Wait for the seat and its background commands to finish or stop the seat before removing it.",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::LeadSeatRemoval,
        ))) => tool_error(
            "lead_seat_removal",
            "the project lead and your own seat cannot be removed",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::Pod(hull_store::PodErrorKind::InvalidName),
        ))) => tool_error(
            "invalid_pod_name",
            "pod names must be nonempty, contain no control characters, and be at most 128 characters",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::Pod(hull_store::PodErrorKind::NameAlreadyExists),
        ))) => tool_error(
            "pod_name_already_exists",
            "a pod with that name already exists in this project; choose a different name",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::InvalidSeatInput(hull_store::SeatInputKind::Name),
        ))) => tool_error(
            "invalid_seat_name",
            "seat names must be nonempty and contain no control characters",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::SeatNotFound,
        ))) => tool_error(
            "seat_not_found",
            "the seat was not found in this project; read the project seat list and use one of its IDs",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Team(
            hull_store::TeamErrorKind::Pod(hull_store::PodErrorKind::NotFound),
        ))) => tool_error(
            "pod_not_found",
            "the pod was not found in this project; read the project roster and use one of its pod IDs",
        ),
        error => tool_error(fallback, error.to_string()),
    }
}

fn invalid_mission_command(message: &str) -> ToolOutcome {
    tool_error("invalid_mission_command", message)
}

fn mission_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Project(
            hull_store::ProjectErrorKind::Archived,
        ))) => tool_error(
            "project_archived",
            "missions cannot be created in an archived project",
        ),
        error => tool_error("mission_creation_failed", error.to_string()),
    }
}

fn invalid_slice_arguments() -> ToolOutcome {
    tool_error(
        "invalid_slice_command",
        "slice creation requires an existing mission ID and a nonempty name",
    )
}

fn slice_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Work(
            hull_store::WorkErrorKind::MissionNotFound,
        ))) => tool_error(
            "mission_not_found",
            "the mission was not found in this project; read the project mission list and use one of its IDs",
        ),
        RuntimeError::Store(RuntimeStoreFailure(crate::StoreError::Project(
            hull_store::ProjectErrorKind::Archived,
        ))) => tool_error(
            "project_archived",
            "slices cannot be created in an archived project",
        ),
        error => tool_error("slice_creation_failed", error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_create_seat_arguments;
    use hull_core::ToolOutcome;

    #[test]
    fn a_pod_name_instead_of_an_id_is_named_in_the_seat_error() {
        let arguments =
            serde_json::json!({"name": "Alpha", "instructions": "go", "pod": "Frontend"});
        let Err(ToolOutcome::Error { message, .. }) = parse_create_seat_arguments(&arguments)
        else {
            panic!("a pod name is not a pod ID");
        };
        assert!(message.contains("`pod`") && message.contains("project.create_pod"));
    }
}
