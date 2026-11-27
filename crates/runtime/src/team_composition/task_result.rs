use crate::runtime_error::RuntimeStoreFailure;
use crate::{
    AttemptId, ProjectId, RunId, Runtime, RuntimeError, SeatId, StoreError, TaskId, ToolCall,
    ToolExecutionContext, ToolOutcome,
};
use hull_core::RunState;
use hull_store::{TaskResultCursor, TaskResultPage, TaskResultPageRequest};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadProjectTaskResultArguments {
    task_id: TaskId,
    cursor: Option<TaskResultCursor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadHostTaskResultArguments {
    project_id: ProjectId,
    task_id: TaskId,
    cursor: Option<TaskResultCursor>,
}

#[derive(Clone, Copy)]
enum TaskResultCaller {
    Project { run: RunId, owner: SeatId },
    Hull { run: RunId, attempt: AttemptId },
}

struct TaskResultReadInput {
    project: ProjectId,
    task: TaskId,
    caller: TaskResultCaller,
    cursor: Option<TaskResultCursor>,
}

pub(crate) async fn read_project_task_result(
    runtime: &Runtime,
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) =
        serde_json::from_value::<ReadProjectTaskResultArguments>(call.arguments().clone())
    else {
        return ToolOutcome::Error {
            code: "invalid_arguments".into(),
            message: "pass a task_id from the current project".into(),
        };
    };
    read_task_result_page(
        runtime,
        TaskResultReadInput {
            project,
            task: arguments.task_id,
            caller: TaskResultCaller::Project { run, owner },
            cursor: arguments.cursor,
        },
        cancellation,
    )
    .await
}

pub(crate) async fn read_host_task_result(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) =
        serde_json::from_value::<ReadHostTaskResultArguments>(call.arguments().clone())
    else {
        return ToolOutcome::Error {
            code: "invalid_arguments".into(),
            message: "pass a project_id and task_id from an active project".into(),
        };
    };
    read_task_result_page(
        runtime,
        TaskResultReadInput {
            project: arguments.project_id,
            task: arguments.task_id,
            caller: TaskResultCaller::Hull {
                run: context.run.run,
                attempt: context.attempt,
            },
            cursor: arguments.cursor,
        },
        cancellation,
    )
    .await
}

async fn read_task_result_page(
    runtime: &Runtime,
    input: TaskResultReadInput,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let TaskResultReadInput {
        project,
        task,
        caller,
        cursor,
    } = input;
    let cursor_supplied = cursor.is_some();
    let request = cursor.map_or(
        TaskResultPageRequest::Start,
        TaskResultPageRequest::Continue,
    );
    let result = runtime
        .store_call(move |store| match caller {
            TaskResultCaller::Project { run, owner } => {
                store.latest_task_result_page_for_owner(run, owner, project, task, request)
            }
            TaskResultCaller::Hull { run, attempt } => {
                store.latest_task_result_page_for_hull_owner(run, attempt, project, task, request)
            }
        })
        .await;
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let page = match result {
        Ok(Some(page)) => page,
        Ok(None) if cursor_supplied => return invalid_cursor(),
        Ok(None) => return unavailable(),
        Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Read(
            hull_store::ReadErrorKind::CursorSigningUnavailable,
        )))) => {
            return ToolOutcome::Error {
                code: "task_result_unavailable".into(),
                message: "task-result pagination is unavailable because cursor integrity protection could not be used".into(),
            };
        }
        Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor,
        )))) => {
            return invalid_cursor();
        }
        Err(RuntimeError::Store(RuntimeStoreFailure(
            StoreError::Todo(hull_store::TodoErrorKind::NotAuthorized)
            | StoreError::Work(hull_store::WorkErrorKind::WrongOwner)
            | StoreError::Run(hull_store::RunErrorKind::NotFound)
            | StoreError::Run(hull_store::RunErrorKind::InvalidTransition),
        ))) => {
            return ToolOutcome::Error {
                code: "not_authorized".into(),
                message: "run is not authorized for this project".into(),
            };
        }
        Err(_) => return unavailable(),
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    task_result_page_response(project, task, page)
}

fn task_result_page_response(
    project: ProjectId,
    task: TaskId,
    page: TaskResultPage,
) -> ToolOutcome {
    let (record, result, scan_complete, next_cursor, page_guidance) = match page {
        TaskResultPage::Scanning { run, cursor } => (
            run,
            None,
            false,
            Some(cursor),
            Some(
                "The transcript scan is incomplete. Pass next_cursor unchanged to continue; do not report that no result exists yet.",
            ),
        ),
        TaskResultPage::Text {
            run,
            text,
            next_cursor,
            ..
        } => (run, Some(text), true, next_cursor, None),
        TaskResultPage::NoResult { run } => (run, None, true, None, None),
    };
    let guidance = page_guidance.or_else(|| task_result_guidance(record.state, result.is_some()));
    let mut response = serde_json::json!({
        "project": project,
        "task": task,
        "run": record.context.run,
        "owner": record.context.owner,
        "run_state": record.state,
        "result": result,
        "scan_complete": scan_complete,
        "guidance": guidance,
    });
    if let Some(cursor) = next_cursor {
        let Ok(cursor) = serde_json::to_value(cursor) else {
            return unavailable();
        };
        let Some(object) = response.as_object_mut() else {
            return unavailable();
        };
        object.insert("next_cursor".into(), cursor);
    }
    match serde_json::to_string(&response) {
        Ok(text) => crate::tools::tool_success(text),
        Err(_) => unavailable(),
    }
}

fn task_result_guidance(state: RunState, has_result: bool) -> Option<&'static str> {
    match (state, has_result) {
        (RunState::Completed, true) => None,
        (RunState::Running, _) => {
            Some("The worker run is still active; read this task result again after it finishes.")
        }
        (RunState::Completed, false) => Some(
            "The worker run completed without a final text reply. Check project.list_active_work before reporting a result.",
        ),
        (RunState::Interrupted | RunState::Failed | RunState::Cancelled, _) => Some(
            "No completed worker result is available. Check project.list_active_work before deciding whether to retry or reassign the work.",
        ),
    }
}

fn invalid_cursor() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_cursor".into(),
        message: "The task result cursor is invalid or stale. Start a fresh read without a cursor if needed; do not reuse this cursor.".into(),
    }
}

fn unavailable() -> ToolOutcome {
    ToolOutcome::Error {
        code: "task_result_unavailable".into(),
        message: "the task result could not be read".into(),
    }
}
