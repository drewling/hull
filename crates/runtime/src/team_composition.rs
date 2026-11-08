use crate::{
    Actor, CommandId, CreateMissionInput, CreatePodInput, CreateSliceInput, CreateWorkInput, PodId,
    ProjectId, ProjectMutationContext, RenamePodInput, RenameSeatInput, RunId, Runtime,
    RuntimeError, SeatId, SetSeatPodInput, ToolCall, ToolOutcome,
};
use hull_core::{
    ContentBlock, Message, MessageId, MissionId, ProjectRelativePath, QueueItemId, Role, Scope,
    SliceId, SourceRevision, TaskId, WakeId,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

const PROJECT_SEAT_LOOKUP_LIMIT: usize = 500;

mod reads;
pub(super) use reads::{
    list_project_active_work, list_project_missions, list_project_seats, read_project_seat_plan,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMissionArguments {
    name: String,
    goal: Option<String>,
    done_condition: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSliceArguments {
    mission_id: MissionId,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSeatArguments {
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
        return ToolOutcome::Unknown {
            reason: "mission creation was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<CreateMissionArguments>(call.arguments().clone())
    else {
        return ToolOutcome::Error {
            code: "invalid_mission_command".into(),
            message: "mission creation requires a nonempty name".into(),
        };
    };
    if arguments.name.trim().is_empty() {
        return ToolOutcome::Error {
            code: "invalid_mission_command".into(),
            message: "mission creation requires a nonempty name".into(),
        };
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
        return ToolOutcome::Error {
            code: "invalid_mission_command".into(),
            message: "mission goal and done condition must be nonempty when provided".into(),
        };
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "mission creation did not start; no change was applied".into(),
        };
    }
    let mission = MissionId::from_uuid(call.id().as_uuid());
    let input = CreateMissionInput {
        command_id: CommandId::from_uuid(call.id().as_uuid()),
        project,
        mission,
        name: arguments.name,
        goal: arguments.goal,
        done_condition: arguments.done_condition,
    };
    match runtime.create_mission_for_lead(input, run, owner).await {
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
        return ToolOutcome::Unknown {
            reason: "slice creation was admitted but did not start".into(),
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
        return ToolOutcome::Unknown {
            reason: "slice creation did not start; no change was applied".into(),
        };
    }
    let Ok(parent) = Scope::new(project, Some(arguments.mission_id), None) else {
        return invalid_slice_arguments();
    };
    let slice = SliceId::from_uuid(call.id().as_uuid());
    let input = CreateSliceInput {
        command_id: CommandId::from_uuid(call.id().as_uuid()),
        parent,
        slice,
        name: arguments.name,
    };
    match runtime.create_slice_for_lead(input, run, owner).await {
        Ok(_) => success(format!("Created slice {slice}.")),
        Err(error) => slice_command_failure(error),
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // Keep the durable purpose write, seat association, and first-work handoff ordered.
pub(super) async fn create_seat(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    owner: SeatId,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "seat creation was admitted but did not start".into(),
        };
    }
    let arguments = match parse_create_seat_arguments(call.arguments()) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    if arguments.name.trim().is_empty() {
        return invalid_seat_arguments();
    }

    let roster = match seat_creation_roster(runtime, project, true).await {
        Ok(Some(roster)) => roster,
        Ok(None) => return project_roster_unavailable(),
        Err(outcome) => return outcome,
    };
    if let Some(pod) = arguments.pod
        && !roster.pods.iter().any(|row| row.id == pod)
    {
        return ToolOutcome::Error {
            code: "invalid_team_command".into(),
            message: "the requested pod was not found in this project".into(),
        };
    }

    let project_root = roster.project.root.clone();
    let instructions = match resolve_seat_instructions(
        arguments.instructions,
        arguments.instructions_path,
        project_root.clone(),
    )
    .await
    {
        Ok(instructions) => instructions,
        Err(outcome) => return outcome,
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "seat creation did not start; no change was applied".into(),
        };
    }

    let call_uuid = call.id().as_uuid();
    let seat = SeatId::from_uuid(call_uuid);
    let Some(project_root) = project_root else {
        return ToolOutcome::Error {
            code: "project_root_unavailable".into(),
            message: "the current project root is unavailable for reusable seat instructions"
                .into(),
        };
    };
    let Ok(path) = ProjectRelativePath::new(format!(".hull/seat-instructions/{seat}.md")) else {
        return invalid_seat_arguments();
    };
    let write = runtime
        .write_project_file_for_turn(
            project,
            project_root,
            mutation,
            path.clone(),
            None,
            instructions.clone().into_bytes(),
            cancellation.clone(),
        )
        .await;
    let source = match write {
        Ok(Some(write)) => SourceRevision::new(path.clone(), write.new_hash),
        Ok(None) => {
            return ToolOutcome::Error {
                code: "seat_instructions_conflict".into(),
                message: "the reusable instruction file already exists; no seat was created".into(),
            };
        }
        Err(_) => return ToolOutcome::Unknown {
            reason: "reusable seat instructions may have been written; inspect the project file before retrying".into(),
        },
    };
    let seat_name = arguments.name;
    let tool_round = mutation.tool_round;
    let created = runtime
        .store_call(move |store| {
            store.create_seat_with_portable_instructions(
                CommandId::from_uuid(call_uuid),
                project,
                seat,
                &seat_name,
                "worker",
                &source,
                run,
                owner,
                tool_round,
            )
        })
        .await;
    if let Err(error) = created {
        return seat_command_failure(error);
    }

    if let Some(pod) = arguments.pod {
        let assignment = SetSeatPodInput {
            command_id: CommandId::from_uuid(uuid::Uuid::new_v5(&call_uuid, b"seat-pod")),
            project,
            seat,
            pod: Some(pod),
            actor: Actor::Seat(actor),
        };
        if runtime
            .set_seat_pod_for_lead(assignment, run, owner)
            .await
            .is_err()
        {
            return ToolOutcome::Unknown {
                reason: "the seat was created, but pod assignment is uncertain; read the project roster before retrying".into(),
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
        "Created seat {seat}, saved its reusable instructions at {path}, and sent them as the first message in work {task}. Future generations use the saved revision. Undo is unavailable for this tool round."
    ))
}

async fn seat_creation_roster(
    runtime: &Runtime,
    project: ProjectId,
    required: bool,
) -> Result<Option<crate::ProjectRoster>, ToolOutcome> {
    if !required {
        return Ok(None);
    }
    match runtime
        .project_roster(project, PROJECT_SEAT_LOOKUP_LIMIT)
        .await
    {
        Ok(roster) if roster.project.id == project => Ok(Some(roster)),
        Ok(_) | Err(_) => Err(project_roster_unavailable()),
    }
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
    let task_command = CommandId::from_uuid(uuid::Uuid::new_v5(
        &call_uuid,
        b"seat-first-message-command",
    ));
    let obligation = QueueItemId::from_uuid(uuid::Uuid::new_v5(
        &call_uuid,
        b"seat-first-message-obligation",
    ));
    let message = Message::new(
        MessageId::from_uuid(uuid::Uuid::new_v5(&call_uuid, b"seat-first-message")),
        Role::User,
        vec![ContentBlock::Text { text: instructions }],
    );
    let Ok(scope) = Scope::new(project, None, None) else {
        return Err(invalid_seat_arguments());
    };
    let work = runtime
        .create_project_lead_work(
            CreateWorkInput {
                command_id: task_command,
                task,
                scope,
                title: "Initial seat instructions".into(),
                outcome: "Understand the Lead's instructions before taking project work".into(),
                done_condition:
                    "Read the instructions and be ready for the next delegated assignment.".into(),
                first_obligation: obligation,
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
        return Err(ToolOutcome::Unknown {
            reason: "the seat was created, but delivery of its first instructions is uncertain; read project work before retrying".into(),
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
        return ToolOutcome::Unknown {
            reason: "pod creation was admitted but did not start".into(),
        };
    }
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let pod = PodId::from_uuid(call.id().as_uuid());
    let Some(name) = call
        .arguments()
        .get("name")
        .and_then(serde_json::Value::as_str)
    else {
        return invalid_arguments();
    };
    match runtime
        .create_pod_for_lead(
            CreatePodInput {
                command_id,
                project,
                pod,
                name: name.to_owned(),
                actor: Actor::Seat(actor),
            },
            run,
            owner,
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
        return ToolOutcome::Unknown {
            reason: "seat assignment was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<SetSeatPodArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let assignment = arguments
        .pod
        .map_or_else(|| "Ungrouped".to_owned(), |pod| pod.to_string());
    match runtime
        .set_seat_pod_for_lead(
            SetSeatPodInput {
                command_id,
                project,
                seat: arguments.seat,
                pod: arguments.pod,
                actor: Actor::Seat(actor),
            },
            run,
            owner,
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
        return ToolOutcome::Unknown {
            reason: "pod rename was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<RenamePodArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let pod = arguments.pod;
    match runtime
        .rename_pod_for_lead(
            RenamePodInput {
                command_id,
                project,
                pod,
                name: arguments.name,
                actor: Actor::Seat(actor),
            },
            run,
            owner,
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
        return ToolOutcome::Unknown {
            reason: "seat rename was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<RenameSeatArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let seat = arguments.seat;
    match runtime
        .rename_seat_for_lead(
            RenameSeatInput {
                command_id,
                project,
                seat,
                name: arguments.name,
                actor: Actor::Seat(actor),
            },
            run,
            owner,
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

fn project_roster_unavailable() -> ToolOutcome {
    ToolOutcome::Error {
        code: "project_roster_unavailable".into(),
        message: "the current project roster is unavailable".into(),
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
        _ => ToolOutcome::Unknown {
            reason: "seat creation outcome is uncertain; read the project roster before retrying"
                .into(),
        },
    }
}

fn command_failure(error: RuntimeError) -> ToolOutcome {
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
                code: "team_command_rejected".into(),
                message:
                    "team command was rejected; read the project roster and correct its inputs"
                        .into(),
            }
        }
        _ => ToolOutcome::Unknown {
            reason: "team command outcome is uncertain; read the project roster before retrying"
                .into(),
        },
    }
}

fn mission_command_failure(error: RuntimeError) -> ToolOutcome {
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
                code: "mission_creation_rejected".into(),
                message: "mission creation was rejected; inspect the current project's mission list before issuing a new creation".into(),
            }
        }
        _ => ToolOutcome::Unknown {
            reason: "mission creation outcome is uncertain; read the current project's mission list before retrying".into(),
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
        _ => ToolOutcome::Unknown {
            reason: "slice creation outcome is uncertain; read the current project's mission list before retrying".into(),
        },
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
