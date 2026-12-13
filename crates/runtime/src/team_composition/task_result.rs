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

pub(crate) fn completed_task_result(
    call: &ToolCall,
    outcome: &ToolOutcome,
) -> Option<(TaskId, RunId, String)> {
    if call
        .arguments()
        .get("cursor")
        .is_some_and(|cursor| !cursor.is_null())
    {
        return None;
    }
    let ToolOutcome::Success { content } = outcome else {
        return None;
    };
    let [hull_core::ContentBlock::Text { text }] = content.as_slice() else {
        return None;
    };
    let response: serde_json::Value = serde_json::from_str(text).ok()?;
    if response.get("run_state")?.as_str()? != "completed" || response.get("next_cursor").is_some()
    {
        return None;
    }
    Some((
        serde_json::from_value(response.get("task")?.clone()).ok()?,
        serde_json::from_value(response.get("run")?.clone()).ok()?,
        response.get("result")?.as_str()?.to_owned(),
    ))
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
    let (record, result, next_cursor) = match page {
        TaskResultPage::Text {
            run,
            text,
            next_cursor,
            ..
        } => (run, Some(text), next_cursor),
        TaskResultPage::NoResult { run } => (run, None, None),
    };
    let guidance = task_result_guidance(record.state, result.is_some());
    let failure_reason = (record.state == RunState::Failed)
        .then_some(record.error.as_deref())
        .flatten();
    let mut response = serde_json::json!({
        "project": project,
        "task": task,
        "run": record.context.run,
        "owner": record.context.owner,
        "run_state": record.state,
        "failure_reason": failure_reason,
        "result": result,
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
        (RunState::Running, _) => Some(
            "The worker run is still active and its outcome reaches you automatically when it ends. End your turn instead of polling.",
        ),
        (RunState::Completed, false) => Some(
            "The worker run completed without a final text reply. Ask the seat for the result, or reassign the work.",
        ),
        (RunState::Failed, _) => Some(
            "The last attempt failed (see failure_reason). The task is still pending and recoverable: message the seat again to retry, or reassign it.",
        ),
        (RunState::Interrupted | RunState::Cancelled, _) => Some(
            "The last attempt was stopped before it finished. The task is still pending: message the seat again to continue, or reassign it.",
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

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{RunContext, RunRecord, RunTarget, ToolCall, ToolCallId};

    #[test]
    fn completed_task_result_requires_a_first_completed_page() {
        let (task, run) = (TaskId::new(), RunId::new());
        let call = ToolCall::new(
            ToolCallId::new(),
            "project.read_task_result",
            serde_json::json!({}),
        )
        .unwrap();
        let outcome = ToolOutcome::Success {
            content: vec![hull_core::ContentBlock::Text {
                text: serde_json::json!({
                    "task": task,
                    "run": run,
                    "run_state": "completed",
                    "result": "done"
                })
                .to_string(),
            }],
        };
        assert_eq!(
            completed_task_result(&call, &outcome),
            Some((task, run, "done".into()))
        );
        let continuation = ToolCall::new(
            ToolCallId::new(),
            "project.read_task_result",
            serde_json::json!({"cursor":"opaque"}),
        )
        .unwrap();
        assert_eq!(completed_task_result(&continuation, &outcome), None);
    }

    #[test]
    fn a_failed_run_returns_its_reason_and_says_the_task_is_recoverable() {
        let project = ProjectId::new();
        let record = RunRecord {
            context: RunContext {
                run: RunId::new(),
                owner: SeatId::new(),
                target: RunTarget::Project {
                    project,
                    task: TaskId::new(),
                },
            },
            state: RunState::Failed,
            attempt: AttemptId::from_number(1).unwrap(),
            route_id: "route".into(),
            model: "model".into(),
            error: Some("A configured hook failed, so the run stopped.".into()),
            source_task_id: None,
        };
        let outcome = task_result_page_response(
            project,
            TaskId::new(),
            TaskResultPage::NoResult { run: record },
        );
        let ToolOutcome::Success { content } = outcome else {
            panic!("expected a success outcome");
        };
        let text = format!("{content:?}");
        assert!(text.contains("A configured hook failed"), "{text}");
        assert!(text.contains("recoverable"), "{text}");
    }
}
