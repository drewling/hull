use super::{ToolBackend, ToolRegistration, schema};
use crate::{
    CommandId, ContentBlock, ProjectOperationRef, Runtime, RuntimeError, ToolExecutionContext,
};
use hull_core::{
    ArtifactRef, ProjectId, QueueItemId, SeatId, ToolCall, ToolOutcome, WorkHandoffContext,
};
use hull_store::QueueItemState;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

impl ToolRegistration {
    /// Registers contextual handoff of the active work obligation to another project seat.
    #[must_use]
    pub fn project_handoff_work(project: ProjectId) -> Self {
        let schema = schema(
            "project.handoff_work",
            serde_json::json!({
                "type": "object",
                "description": "Hand active work to another project seat with a bounded outcome summary and next action. Evidence must be selected from references already attached to this task's active source obligation. Evidence is delivered as pointers only, not file contents, and may later be unavailable or changed. Use an empty evidence list when there are no attached references.",
                "properties": {
                    "to_owner": {"type": "string", "description": "ID of a different seat in this project that should own the next work obligation."},
                    "summary": {"type": "string", "maxLength": 8192, "description": "Required nonblank summary of the outcome so far, at most 8 KiB of UTF-8 text."},
                    "next_action": {"type": "string", "maxLength": 8192, "description": "Required nonblank, concrete next action for the receiving seat, at most 8 KiB of UTF-8 text."},
                    "evidence": {
                        "type": "array",
                        "maxItems": 32,
                        "description": "Up to 32 distinct ArtifactRef values already attached to this task's active source obligation. These are pointers, not copied content.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "content_hash": {"type": "string"},
                                "media_type": {"type": ["string", "null"]}
                            },
                            "required": ["path", "content_hash", "media_type"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["to_owner", "summary", "next_action", "evidence"],
                "additionalProperties": false
            }),
        );
        Self {
            backend: ToolBackend::ProjectHandoffWork { project },
            schema,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffWorkArguments {
    to_owner: SeatId,
    summary: String,
    next_action: String,
    evidence: Vec<ArtifactRef>,
}

pub(crate) async fn handoff_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    operation: ProjectOperationRef,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "work handoff was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<HandoffWorkArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    let handoff_context = WorkHandoffContext {
        summary: arguments.summary,
        next_action: arguments.next_action,
        evidence: arguments.evidence,
    };
    if handoff_context.validate().is_err() || arguments.to_owner == context.run.owner.seat {
        return invalid_arguments();
    }

    let task = context.run.task;
    let project = context.run.scope.project();
    let snapshot = match runtime
        .work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return handoff_rejected(),
        Err(error) => return command_failure(error),
    };
    let call_uuid = call.id().as_uuid();
    let successor = QueueItemId::from_uuid(call_uuid);
    let Some(source) = handoff_source(&snapshot, context.run.owner.seat, successor) else {
        return handoff_rejected();
    };
    let task = context.run.task;
    let to_owner = arguments.to_owner;
    let from_owner = context.run.owner.seat;
    let fence = context.run.owner;
    match runtime
        .store_call(move |store| {
            store.handoff_with_context_and_permit(
                CommandId::from_uuid(call_uuid),
                task,
                source,
                successor,
                from_owner,
                to_owner,
                fence,
                &handoff_context,
                &operation,
            )
        })
        .await
    {
        Ok(_) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Handed off work {task} to seat {}.", arguments.to_owner),
            }],
        },
        Err(error) => command_failure(error),
    }
}

fn handoff_source(
    snapshot: &hull_store::WorkSnapshot,
    owner: SeatId,
    successor: QueueItemId,
) -> Option<QueueItemId> {
    if let Some(prior) = snapshot.obligations.iter().find_map(|obligation| {
        let handoff = obligation.handoff.as_ref()?;
        (obligation.id == successor
            && handoff.task == snapshot.task
            && handoff.successor == successor
            && handoff.from_owner == owner)
            .then_some(handoff.source)
    }) {
        return Some(prior);
    }

    let mut active = snapshot.obligations.iter().filter(|obligation| {
        obligation.owner == owner && obligation.state == QueueItemState::Pending
    });
    let source = active.next()?.id;
    active.next().is_none().then_some(source)
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_handoff".into(),
        message: "handoff needs a different project seat, a nonblank summary and next action, and up to 32 attached evidence references".into(),
    }
}

fn handoff_rejected() -> ToolOutcome {
    ToolOutcome::Error {
        code: "handoff_rejected".into(),
        message: "handoff was rejected; verify this run owns one active work obligation and the target is a project seat".into(),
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
            handoff_rejected()
        }
        _ => ToolOutcome::Unknown {
            reason: "handoff outcome is uncertain; read project work before retrying".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        AttemptId, EffectId, EventCursor, ProjectId, RunContext, RunId, Scope, TaskId, Timestamp,
        ToolCallId,
    };
    use hull_store::{CreateWorkInput, Store};
    use serde_json::json;
    use tempfile::TempDir;

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "One real tool invocation sequence proves exact replay and changed-payload conflict after source closure."
    )]
    async fn tool_retry_replays_receipt_and_rejects_changed_payload() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let task = TaskId::new();
        let owner = SeatId::new();
        let target = SeatId::new();
        let changed_target = SeatId::new();
        let source = QueueItemId::new();
        store
            .create_project(CommandId::new(), project, "Handoff replay")
            .unwrap();
        for (seat, name) in [
            (owner, "Owner"),
            (target, "Target"),
            (changed_target, "Changed target"),
        ] {
            store
                .create_seat(CommandId::new(), project, seat, name, "worker")
                .unwrap();
        }
        store
            .create_work(CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Retry work".into(),
                outcome: "One successor".into(),
                done_condition: "One wake".into(),
                first_obligation: source,
                owner,
                source_revision: None,
            })
            .unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let fence = store
            .acquire_owner(
                owner,
                "handoff-retry-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
                &operation.as_ref(),
            )
            .unwrap()
            .fence;
        let runtime = Runtime::new(
            store.clone(),
            directory.path().to_path_buf(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let context = ToolExecutionContext {
            run: RunContext::new(
                RunId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                Vec::new(),
            ),
            attempt: AttemptId::new(),
            effect: EffectId::new(),
        };
        let call_id = ToolCallId::new();
        let call = ToolCall::new(
            call_id,
            "project.handoff_work",
            json!({
                "to_owner": target.to_string(),
                "summary": "The first pass found the key issue.",
                "next_action": "Implement the smallest safe fix.",
                "evidence": []
            }),
        )
        .unwrap();

        let first = handoff_work(
            &runtime,
            context.clone(),
            &call,
            CancellationToken::new(),
            operation.as_ref(),
        )
        .await;
        assert!(
            matches!(&first, ToolOutcome::Success { .. }),
            "first handoff result: {first:?}"
        );
        let successor = QueueItemId::from_uuid(call_id.as_uuid());
        let after_first = runtime.work_snapshot(project, task, 8).await.unwrap();
        assert!(after_first.obligations.iter().any(|obligation| {
            obligation.id == source
                && obligation.state == QueueItemState::HandedOff
                && obligation.successor == Some(successor)
        }));

        let replay = handoff_work(
            &runtime,
            context.clone(),
            &call,
            CancellationToken::new(),
            operation.as_ref(),
        )
        .await;
        assert!(
            matches!(&first, ToolOutcome::Success { .. }),
            "first handoff result: {first:?}"
        );
        assert_eq!(replay, first);

        let before_conflict = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events
            .len();
        let changed_call = ToolCall::new(
            call_id,
            "project.handoff_work",
            json!({
                "to_owner": changed_target.to_string(),
                "summary": "The first pass found the key issue.",
                "next_action": "Implement the smallest safe fix.",
                "evidence": []
            }),
        )
        .unwrap();
        let conflict = handoff_work(
            &runtime,
            context,
            &changed_call,
            CancellationToken::new(),
            operation.as_ref(),
        )
        .await;
        assert!(matches!(
            conflict,
            ToolOutcome::Error { ref code, .. } if code == "handoff_rejected"
        ));
        assert_eq!(
            runtime
                .events_after(project, EventCursor::ZERO)
                .await
                .unwrap()
                .events
                .len(),
            before_conflict
        );
        assert_eq!(
            runtime
                .pending_wakes_due(project, Timestamp::from_utc(chrono::Utc::now()), 8)
                .await
                .unwrap()
                .len(),
            1
        );
        let snapshot = runtime.work_snapshot(project, task, 8).await.unwrap();
        assert_eq!(snapshot.obligations.len(), 2);
        assert!(snapshot.obligations.iter().any(|obligation| {
            obligation.id == successor
                && obligation.owner == target
                && obligation.state == QueueItemState::Pending
        }));

        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
