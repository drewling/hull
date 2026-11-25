use crate::team_definition_file::ProjectTeamDefinitionWritePolicy;
use crate::{
    Actor, CreateMissionInput, CreatePodInput, CreateSliceInput, CreateWorkInput, PodId, ProjectId,
    RenamePodInput, RenameSeatInput, RunId, Runtime, RuntimeError, SeatId, SetSeatPodInput,
    ToolCall, ToolOutcome,
};
use hull_core::{
    ContentBlock, Message, MessageId, MissionId, ProjectRelativePath, Role, Scope, SliceId, TaskId,
    WakeId,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

const PROJECT_SEAT_LOOKUP_LIMIT: usize = 500;

mod reads;
mod task_result;
mod work_outcome;
pub(crate) use reads::MissionListTool;
pub(super) use reads::{
    list_active_work_of_project, list_project_active_work, list_project_seats,
    list_seats_of_project,
};
pub(super) use task_result::{read_host_task_result, read_project_task_result};
pub(super) use work_outcome::read_project_work_outcome;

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
    instructions: Option<String>,
    instructions_path: Option<String>,
    pod: Option<PodId>,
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "mission creation was admitted but did not start".into(),
        };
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "mission creation did not start; no change was applied".into(),
        };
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
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            move |store| store.create_mission_for_run_owner(input, run, owner),
        )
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "slice creation was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<CreateSliceArguments>(call.arguments().clone())
    else {
        return invalid_slice_arguments();
    };
    if arguments.name.trim().is_empty() {
        return invalid_slice_arguments();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "slice creation did not start; no change was applied".into(),
        };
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
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            move |store| store.create_slice_for_run_owner(input, run, owner),
        )
        .await
    {
        Ok(_) => success(format!("Created slice {slice}.")),
        Err(error) => slice_command_failure(error),
    }
}

pub(super) async fn create_seat(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    owner: SeatId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat creation was admitted but did not start".into(),
        };
    }
    let arguments = match parse_create_seat_arguments(call.arguments()) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    if arguments.name.trim().is_empty() {
        return invalid_seat_arguments();
    }

    let project_root = match project_root_for_seat_creation(
        runtime,
        project,
        arguments.pod.as_ref(),
        arguments.instructions_path.is_some(),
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
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat creation did not start; no change was applied".into(),
        };
    }

    let call_uuid = call.id().as_uuid();
    let seat = SeatId::from_uuid(call_uuid);
    let name = arguments.name;
    let initial_model = match runtime.initial_seat_model() {
        Ok(model) => model,
        Err(error) => {
            return ToolOutcome::Error {
                code: "seat_model_unavailable".into(),
                message: error.to_string(),
            };
        }
    };
    let created = runtime
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            move |store| {
                store.create_seat_for_run(
                    hull_core::CreateSeatInput {
                        project,
                        seat,
                        name,
                        role: "worker".into(),
                        actor: Actor::Seat(actor),
                        initial_model,
                    },
                    run,
                    owner,
                )
            },
        )
        .await;
    if let Err(error) = created {
        return seat_command_failure(error);
    }

    if let Some(pod) = arguments.pod {
        let assignment = SetSeatPodInput {
            project,
            seat,
            pod: Some(pod),
            actor: Actor::Seat(actor),
        };
        if let Err(error) = runtime
            .store_change_with_team_definition(
                project,
                Some(project),
                None,
                ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
                move |store| store.set_seat_pod_for_run_owner(assignment, run, owner),
            )
            .await
        {
            return match error {
                RuntimeError::ProjectTeamDefinitionSyncFailed => ToolOutcome::Error {
                    code: "project_team_definition_sync_failed".into(),
                    message: format!(
                        "seat {seat} was created but remains unassigned because the project team-file update failed; its initial instructions were not sent. Resolve the sync issue, then assign the seat and send those instructions."
                    ),
                },
                error => command_failure(error),
            };
        }
    }

    let task = match create_first_instruction_work(
        runtime,
        project,
        seat,
        run,
        owner,
        call_uuid,
        instructions,
    )
    .await
    {
        Ok(task) => task,
        Err(outcome) => return outcome,
    };

    success(format!(
        "Created seat {seat} and sent its instructions as the first message in work {task}. The instructions are not stored as a reusable prompt."
    ))
}

async fn project_root_for_seat_creation(
    runtime: &Runtime,
    project: ProjectId,
    pod: Option<&PodId>,
    instructions_path: bool,
) -> Result<Option<std::path::PathBuf>, ToolOutcome> {
    if pod.is_none() && !instructions_path {
        return Ok(None);
    }
    let Some(roster) = runtime
        .project_roster_internal(project, PROJECT_SEAT_LOOKUP_LIMIT)
        .await
        .ok()
        .filter(|roster| roster.project.id == project)
    else {
        return Err(ToolOutcome::Error {
            code: "project_roster_unavailable".into(),
            message: "the current project roster is unavailable".into(),
        });
    };
    if let Some(pod) = pod
        && !roster.pods.iter().any(|row| row.id == *pod)
    {
        return Err(ToolOutcome::Error {
            code: "invalid_team_command".into(),
            message: "the requested pod was not found in this project".into(),
        });
    }
    Ok(Some(roster.project.root))
}

async fn resolve_seat_instructions(
    instructions: Option<String>,
    instructions_path: Option<String>,
    project_root: Option<std::path::PathBuf>,
) -> Result<String, ToolOutcome> {
    let instructions = match (instructions, instructions_path) {
        (Some(instructions), None) => instructions,
        (None, Some(path)) => {
            let Ok(relative) = ProjectRelativePath::new(path) else {
                return Err(invalid_seat_arguments());
            };
            let Some(root) = project_root else {
                return Err(ToolOutcome::Error {
                    code: "project_root_unavailable".into(),
                    message: "the current project root is unavailable for seat instructions".into(),
                });
            };
            match tokio::task::spawn_blocking(move || {
                crate::project_file_read::read_project_text(&root, &relative)
            })
            .await
            {
                Ok(Ok(instructions)) => instructions,
                Ok(Err(_)) | Err(_) => {
                    return Err(ToolOutcome::Error {
                        code: "seat_instructions_unavailable".into(),
                        message: "seat instructions could not be read from the current project"
                            .into(),
                    });
                }
            }
        }
        _ => return Err(invalid_seat_arguments()),
    };
    if instructions.trim().is_empty() || instructions.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(invalid_seat_arguments());
    }
    Ok(instructions)
}

async fn create_first_instruction_work(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    owner: SeatId,
    call_uuid: uuid::Uuid,
    instructions: String,
) -> Result<TaskId, ToolOutcome> {
    let task = TaskId::from_uuid(uuid::Uuid::new_v5(&call_uuid, b"seat-first-message-task"));
    let message = Message::new(
        MessageId::from_uuid(uuid::Uuid::new_v5(&call_uuid, b"seat-first-message")),
        Role::User,
        vec![ContentBlock::Text { text: instructions }],
    );
    let Ok(scope) = Scope::new(project, None, None) else {
        return Err(invalid_seat_arguments());
    };
    let work = runtime
        .create_work_for_run_owner(
            CreateWorkInput {
                task,
                scope,
                title: "Initial seat instructions".into(),
                outcome: "Understand the assigned instructions before taking project work".into(),
                done_condition:
                    "Read the instructions and be ready for the next delegated assignment.".into(),
                owner: seat,
                source_revision: None,
            },
            vec![message],
            run,
            owner,
            WakeId::from_uuid(uuid::Uuid::new_v5(&call_uuid, b"seat-first-message-wake")),
        )
        .await;
    if work.is_err() {
        return Err(ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "the seat was created, but delivery of its first instructions is uncertain; read project work before retrying".into(),
        });
    }
    Ok(task)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSeatPodArguments {
    seat: SeatId,
    pod: Option<PodId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenamePodArguments {
    pod: PodId,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameSeatArguments {
    #[serde(rename = "project_id")]
    _project_id: Option<ProjectId>,
    seat: SeatId,
    name: String,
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "pod creation was admitted but did not start".into(),
        };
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
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            move |store| {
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
            },
        )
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat assignment was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<SetSeatPodArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let assignment = arguments
        .pod
        .map_or_else(|| "Ungrouped".to_owned(), |pod| pod.to_string());
    match runtime
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
            move |store| {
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
            },
        )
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "pod rename was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<RenamePodArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let pod = arguments.pod;
    match runtime
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
            move |store| {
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
            },
        )
        .await
    {
        Ok(_) => success(format!("Renamed pod {pod}.")),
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat rename was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<RenameSeatArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let seat = arguments.seat;
    match runtime
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
            move |store| {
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
            },
        )
        .await
    {
        Ok(_) => success(format!("Renamed seat {seat}.")),
        Err(error) => command_failure(error),
    }
}

fn success(text: String) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![ContentBlock::Text { text }],
    }
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_team_command".into(),
        message: "pod command arguments are invalid".into(),
    }
}

fn parse_create_seat_arguments(
    arguments: &serde_json::Value,
) -> Result<CreateSeatArguments, ToolOutcome> {
    if arguments
        .as_object()
        .is_some_and(|object| !object.contains_key("name"))
    {
        return Err(ToolOutcome::Error {
            code: "invalid_seat_command".into(),
            message: "seat creation is missing the required `name` field".into(),
        });
    }
    serde_json::from_value(arguments.clone()).map_err(|_| invalid_seat_arguments())
}

fn invalid_seat_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_seat_command".into(),
        message: "seat creation requires a nonempty name and exactly one nonempty instruction source within the project file limit".into(),
    }
}

fn seat_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            ToolOutcome::Error {
                code: "seat_creation_rejected".into(),
                message:
                    "seat creation was rejected; check the project roster and choose a new name"
                        .into(),
            }
        }
        _ => ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat creation outcome is uncertain; read the project roster before retrying"
                .into(),
        },
    }
}

fn command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(crate::StoreError::InvalidPodName) => ToolOutcome::Error {
            code: "invalid_pod_name".into(),
            message: "pod names must be nonempty, contain no control characters, and be at most 128 characters".into(),
        },
        RuntimeError::Store(crate::StoreError::PodNameAlreadyExists) => ToolOutcome::Error {
            code: "pod_name_already_exists".into(),
            message: "a pod with that name already exists in this project; choose a different name".into(),
        },
        RuntimeError::Store(crate::StoreError::InvalidSeatName) => ToolOutcome::Error {
            code: "invalid_seat_name".into(),
            message: "seat names must be nonempty and contain no control characters".into(),
        },
        RuntimeError::Store(crate::StoreError::SeatNotFound) => ToolOutcome::Error {
            code: "seat_not_found".into(),
            message: "the seat was not found in this project; read the project seat list and use one of its IDs".into(),
        },
        RuntimeError::Store(crate::StoreError::PodNotFound) => ToolOutcome::Error {
            code: "pod_not_found".into(),
            message: "the pod was not found in this project; read the project roster and use one of its pod IDs".into(),
        },
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            ToolOutcome::Error {
                code: "team_command_rejected".into(),
                message:
                    "team command was rejected; read the project roster and correct its inputs"
                        .into(),
            }
        }
        _ => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "team command outcome is uncertain; read the project roster before retrying"
                .into(),
        },
    }
}

fn invalid_mission_command(message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_mission_command".into(),
        message: message.to_owned(),
    }
}

fn mission_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(crate::StoreError::ProjectArchived) => ToolOutcome::Error {
            code: "project_archived".into(),
            message: "missions cannot be created in an archived project".into(),
        },
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            ToolOutcome::Error {
                code: "mission_creation_rejected".into(),
                message: "mission creation was rejected; inspect the current project's mission list before issuing a new creation".into(),
            }
        }
        _ => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "mission creation outcome is uncertain; read the current project's mission list before retrying".into(),
        },
    }
}

fn invalid_slice_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_slice_command".into(),
        message: "slice creation requires an existing mission ID and a nonempty name".into(),
    }
}

fn slice_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(crate::StoreError::MissionNotFound) => ToolOutcome::Error {
            code: "mission_not_found".into(),
            message: "the mission was not found in this project; read the project mission list and use one of its IDs".into(),
        },
        RuntimeError::Store(crate::StoreError::ProjectArchived) => ToolOutcome::Error {
            code: "project_archived".into(),
            message: "slices cannot be created in an archived project".into(),
        },
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            ToolOutcome::Error {
                code: "slice_creation_rejected".into(),
                message: "slice creation was rejected; verify the mission belongs to this project and inspect the mission list before retrying".into(),
            }
        }
        _ => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "slice creation outcome is uncertain; read the current project's mission list before retrying".into(),
        },
    }
}

#[cfg(test)]
mod command_failure_tests {
    use super::{ToolOutcome, command_failure, mission_command_failure, slice_command_failure};
    use crate::{RuntimeError, StoreError};

    fn error_fields(outcome: ToolOutcome) -> (String, String) {
        let ToolOutcome::Error { code, message } = outcome else {
            panic!("expected a definitive tool error");
        };
        (code, message)
    }

    #[test]
    fn duplicate_pod_name_suggests_a_distinct_project_name() {
        assert_eq!(
            error_fields(command_failure(RuntimeError::Store(
                StoreError::PodNameAlreadyExists
            ))),
            (
                "pod_name_already_exists".into(),
                "a pod with that name already exists in this project; choose a different name"
                    .into()
            )
        );
    }

    #[test]
    fn missing_team_references_point_to_the_project_scoped_lists() {
        assert!(
            error_fields(command_failure(RuntimeError::Store(
                StoreError::SeatNotFound
            )))
            .1
            .contains("project seat list")
        );
        assert!(
            error_fields(command_failure(RuntimeError::Store(
                StoreError::PodNotFound
            )))
            .1
            .contains("project roster")
        );
        assert!(
            error_fields(slice_command_failure(RuntimeError::Store(
                StoreError::MissionNotFound
            )))
            .1
            .contains("project mission list")
        );
    }

    #[test]
    fn archived_project_rejection_names_the_blocked_operation() {
        assert!(
            error_fields(mission_command_failure(RuntimeError::Store(
                StoreError::ProjectArchived
            )))
            .1
            .contains("missions cannot be created")
        );
        assert!(
            error_fields(slice_command_failure(RuntimeError::Store(
                StoreError::ProjectArchived
            )))
            .1
            .contains("slices cannot be created")
        );
    }
}

#[cfg(test)]
mod create_seat_argument_error_tests {
    use super::{ToolOutcome, parse_create_seat_arguments};

    #[test]
    fn missing_seat_name_error_identifies_only_the_absent_name_field() {
        let missing_name = serde_json::json!({"instructions": "Start work"});
        let Err(ToolOutcome::Error { code, message }) = parse_create_seat_arguments(&missing_name)
        else {
            panic!("expected missing-name error");
        };
        assert_eq!(code, "invalid_seat_command");
        assert_eq!(
            message,
            "seat creation is missing the required `name` field"
        );
    }
}
