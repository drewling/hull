use crate::runtime_error::RuntimeStoreFailure;
use crate::{
    ProjectId, Runtime, RuntimeError, StoreError, TaskId, ToolCall, ToolExecutionContext,
    ToolOutcome,
};
use hull_core::{WorkOutcomeCursor, WorkOutcomePage};
use hull_store::{TaskResultCursor, TaskResultPage, TaskResultPageRequest};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadWorkOutcomeArguments {
    /// Required from Hull chat; a project seat reads its own project.
    project_id: Option<ProjectId>,
    task_id: TaskId,
    cursor: Option<WorkOutcomeCursor>,
    result_cursor: Option<TaskResultCursor>,
}

/// Reads a task's outcome and latest result for a project seat in its own project, or for the
/// Hull lead in the project the call names.
pub(crate) async fn read_work_outcome(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let seat_project = context.run.project();
    let arguments =
        serde_json::from_value::<ReadWorkOutcomeArguments>(call.arguments().clone()).ok();
    let Some((project, arguments)) =
        arguments.and_then(|arguments| match (seat_project, arguments.project_id) {
            (Some(project), None) | (None, Some(project)) => Some((project, arguments)),
            _ => None,
        })
    else {
        return tool_error(
            "invalid_arguments",
            if seat_project.is_some() {
                "Pass a task_id from the current project and an unchanged next_cursor when continuing."
            } else {
                "Pass a project_id and task_id from an active project."
            },
        );
    };
    let task = arguments.task_id;
    if arguments
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.project != project || cursor.task != task)
    {
        return tool_error(
            "invalid_cursor",
            "Use the work outcome cursor with its original project and task.",
        );
    }
    let cursor = arguments.cursor;
    let request = arguments.result_cursor.map_or(
        TaskResultPageRequest::Start,
        TaskResultPageRequest::Continue,
    );
    let (run, attempt, owner) = (context.run.run, context.attempt, context.run.owner);
    let (outcome, result) = if seat_project.is_some() {
        let run_context = context.run.clone();
        (
            runtime
                .store_call(move |store| {
                    store.get_work_outcome_page_for_run_owner(&run_context, attempt, task, cursor)
                })
                .await,
            runtime
                .store_call(move |store| {
                    store.latest_task_result_page_for_owner(run, owner, project, task, request)
                })
                .await,
        )
    } else {
        (
            runtime.work_outcome_page(project, task, cursor).await,
            runtime
                .store_call(move |store| {
                    store.latest_task_result_page_for_hull_owner(
                        run, attempt, project, task, request,
                    )
                })
                .await,
        )
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    match (outcome, result) {
        (Ok(outcome), Ok(result)) => page_response(task, outcome.as_ref(), result.as_ref()),
        (Err(error), _) | (_, Err(error)) => read_failure(&error),
    }
}

fn page_response(
    task: TaskId,
    outcome: Option<&WorkOutcomePage>,
    result: Option<&TaskResultPage>,
) -> ToolOutcome {
    let attempt = result.map(|page| {
        let (run, result, next_cursor) = match page {
            TaskResultPage::Text {
                run,
                text,
                next_cursor,
                ..
            } => (
                run,
                serde_json::Value::String(text.clone()),
                next_cursor.as_ref(),
            ),
            TaskResultPage::NoResult { run } => (run, serde_json::Value::Null, None),
        };
        let mut attempt = serde_json::json!({
            "run": run.context.run,
            "state": run.state,
            "failure_reason": run.error,
            "result": result,
        });
        if let Some(next_cursor) = next_cursor
            && let Some(object) = attempt.as_object_mut()
        {
            object.insert("next_cursor".into(), serde_json::json!(next_cursor));
        }
        attempt
    });
    let response = serde_json::json!({
        "task": task,
        "attempt": attempt,
        "outcome": outcome,
    });
    match serde_json::to_string(&response) {
        Ok(text) => crate::tools::tool_success(text),
        Err(_) => tool_error(
            "work_outcome_read_failed",
            "The work outcome page could not be encoded; no outcome was changed.",
        ),
    }
}

fn read_failure(error: &RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(RuntimeStoreFailure(StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor,
        ))) => tool_error(
            "invalid_cursor",
            "The work outcome cursor is invalid or belongs to another outcome revision.",
        ),
        RuntimeError::Store(RuntimeStoreFailure(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict,
        ))) => tool_error(
            "revision_conflict",
            "The work outcome changed. Read its first page again before continuing.",
        ),
        RuntimeError::Store(RuntimeStoreFailure(
            StoreError::Work(hull_store::WorkErrorKind::NotAuthorized)
            | StoreError::Todo(hull_store::TodoErrorKind::NotAuthorized)
            | StoreError::Work(hull_store::WorkErrorKind::WrongOwner)
            | StoreError::Run(hull_store::RunErrorKind::NotFound)
            | StoreError::Run(hull_store::RunErrorKind::InvalidTransition),
        )) => tool_error(
            "not_authorized",
            "The current run cannot read that work outcome.",
        ),
        RuntimeError::ShuttingDown => tool_error(
            "runtime_unavailable",
            "The work outcome could not be read because Runtime is shutting down.",
        ),
        _ => tool_error(
            "work_outcome_read_failed",
            "The work outcome page could not be read; no outcome was changed.",
        ),
    }
}

fn tool_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}
