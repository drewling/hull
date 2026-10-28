use crate::{
    Actor, CommandId, ContentBlock, CreatePodInput, OwnerFence, PodId, ProjectId, RenamePodInput,
    RunId, Runtime, RuntimeError, SeatId, SetSeatPodInput, ToolCall, ToolOutcome,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

const PROJECT_SEAT_LOOKUP_LIMIT: usize = 500;

pub(super) async fn list_project_seats(
    runtime: &Runtime,
    project: ProjectId,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let roster = match runtime
        .project_roster(project, PROJECT_SEAT_LOOKUP_LIMIT)
        .await
    {
        Ok(roster) if roster.project.id == project => roster,
        Ok(_) | Err(_) => {
            return ToolOutcome::Error {
                code: "project_roster_unavailable".into(),
                message: "the current project roster is unavailable".into(),
            };
        }
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let seats = roster
        .seats
        .into_iter()
        .filter(|seat| seat.project == project)
        .map(|seat| {
            serde_json::json!({
                "id": seat.id,
                "name": seat.name,
                "role": seat.role,
                "pod_id": seat.pod
            })
        })
        .collect::<Vec<_>>();
    let result = serde_json::json!({
        "seats": seats,
        "truncated": roster.has_more
    });
    match serde_json::to_string(&result) {
        Ok(text) => ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        Err(_) => ToolOutcome::Error {
            code: "project_roster_unavailable".into(),
            message: "the current project roster could not be encoded".into(),
        },
    }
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

pub(super) async fn create_pod(
    runtime: &Runtime,
    project: ProjectId,
    actor: SeatId,
    run: RunId,
    fence: OwnerFence,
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
            fence,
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
    fence: OwnerFence,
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
            fence,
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
    fence: OwnerFence,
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
            fence,
        )
        .await
    {
        Ok(_) => success(format!("Renamed pod {pod}.")),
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
                message: "pod command was rejected; read the project roster and correct its inputs"
                    .into(),
            }
        }
        _ => ToolOutcome::Unknown {
            reason: "pod command outcome is uncertain; read the project roster before retrying"
                .into(),
        },
    }
}
