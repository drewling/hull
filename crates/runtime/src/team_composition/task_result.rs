use crate::{
    ProjectId, RunId, Runtime, RuntimeError, SeatId, StoreError, TaskId, ToolCall, ToolOutcome,
};
use hull_core::{ContentBlock, MessageId, RunState};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

// Each byte can expand to six bytes in the JSON tool response; leave room for metadata.
const TASK_RESULT_PAGE_BYTES: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadProjectTaskResultArguments {
    task_id: TaskId,
    cursor: Option<TaskResultCursor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskResultCursor {
    project: ProjectId,
    task: TaskId,
    run: RunId,
    message: MessageId,
    hash: String,
    offset: usize,
}

type SelectedResult = (
    hull_store::RunRecord,
    Result<Option<(MessageId, String)>, StoreError>,
);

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
    if arguments
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.project != project || cursor.task != arguments.task_id)
    {
        return ToolOutcome::Error {
            code: "invalid_cursor".into(),
            message: "Use the task result cursor with its original project and task.".into(),
        };
    }
    let selected = match load_result(runtime, project, owner, run, arguments.task_id).await {
        Ok(selected) => selected,
        Err(outcome) => return outcome,
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    result_response(project, &arguments, selected)
}

async fn load_result(
    runtime: &Runtime,
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    task: TaskId,
) -> Result<SelectedResult, ToolOutcome> {
    let (record, result) = match runtime
        .store_call(move |store| store.latest_task_result_for_owner(run, owner, project, task))
        .await
    {
        Ok(Some(result)) => result,
        Ok(None) => {
            return Err(ToolOutcome::Error {
                code: "task_result_unavailable".into(),
                message: "the task has no recorded run in the current project".into(),
            });
        }
        Err(RuntimeError::Store(
            StoreError::TodoNotAuthorized
            | StoreError::WrongOwner
            | StoreError::StaleFence
            | StoreError::RunNotFound
            | StoreError::InvalidTransition,
        )) => {
            return Err(ToolOutcome::Error {
                code: "not_authorized".into(),
                message: "run is not authorized for this project".into(),
            });
        }
        Err(_) => {
            return Err(ToolOutcome::Error {
                code: "task_result_unavailable".into(),
                message: "the task result could not be read".into(),
            });
        }
    };
    Ok((record, result))
}

fn result_response(
    project: ProjectId,
    arguments: &ReadProjectTaskResultArguments,
    selected: SelectedResult,
) -> ToolOutcome {
    let (record, result) = selected;
    let result = match result {
        Ok(result) => result,
        Err(_) => {
            return ToolOutcome::Error {
                code: "task_result_unavailable".into(),
                message: "the completed task transcript could not be read".into(),
            };
        }
    };
    let guidance = match (record.state, result.is_some()) {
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
    };
    let (result, next_cursor) = match page_result(
        (project, arguments.task_id, record.context.run),
        result,
        arguments.cursor.as_ref(),
    ) {
        Ok(page) => page,
        Err(outcome) => return outcome,
    };
    let mut response = serde_json::json!({"project": project, "task": arguments.task_id, "run": record.context.run, "owner": record.context.owner, "run_state": record.state, "result": result, "guidance": guidance});
    if let (Some(next), Some(object)) = (next_cursor, response.as_object_mut()) {
        object.insert("next_cursor".into(), next);
    }
    match serde_json::to_string(&response) {
        Ok(text) => ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        Err(_) => ToolOutcome::Error {
            code: "task_result_unavailable".into(),
            message: "the task result could not be encoded".into(),
        },
    }
}

fn page_result(
    scope: (ProjectId, TaskId, RunId),
    result: Option<(MessageId, String)>,
    cursor: Option<&TaskResultCursor>,
) -> Result<(Option<String>, Option<serde_json::Value>), ToolOutcome> {
    let invalid = || ToolOutcome::Error {
        code: "invalid_cursor".into(),
        message: "The task result cursor is invalid or stale.".into(),
    };
    let Some((message, text)) = result else {
        return if cursor.is_some() {
            Err(invalid())
        } else {
            Ok((None, None))
        };
    };
    let hash = hull_core::ContentHash::sha256(text.as_bytes()).to_string();
    let offset = match cursor {
        Some(cursor)
            if cursor.run == scope.2
                && cursor.message == message
                && cursor.hash == hash
                && cursor.offset > 0
                && cursor.offset < text.len()
                && text.is_char_boundary(cursor.offset) =>
        {
            cursor.offset
        }
        Some(_) => return Err(invalid()),
        None => 0,
    };
    let mut end = text
        .len()
        .min(offset.saturating_add(TASK_RESULT_PAGE_BYTES));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let part = text.get(offset..end).ok_or_else(invalid)?;
    let next = (end < text.len()).then(|| serde_json::json!({"project": scope.0, "task": scope.1, "run": scope.2, "message": message, "hash": hash, "offset": end}));
    Ok((Some(part.to_owned()), next))
}
