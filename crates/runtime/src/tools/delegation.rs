use crate::{
    CommandId, ContentBlock, CreateWorkInput, Runtime, RuntimeError, ToolExecutionContext,
};
use hull_core::{
    Message, MessageId, MissionId, QueueItemId, Role, Scope, SliceId, TaskId, ToolCall,
    ToolOutcome, WakeId,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegateWorkArguments {
    title: String,
    outcome: String,
    done_condition: String,
    instruction: String,
    owner: hull_core::SeatId,
    mission: Option<MissionId>,
    slice: Option<SliceId>,
}

pub(crate) async fn delegate_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "work delegation was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<DelegateWorkArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if arguments.instruction.trim().is_empty() {
        return invalid_arguments();
    }
    let project = context.run.scope.project();
    let Ok(scope) = Scope::new(project, arguments.mission, arguments.slice) else {
        return invalid_arguments();
    };
    let call_uuid = call.id().as_uuid();
    let task = TaskId::from_uuid(call_uuid);
    let command_id = CommandId::from_uuid(call_uuid);
    let obligation = QueueItemId::from_uuid(call_uuid);
    let message = Message::new(
        MessageId::from_uuid(call_uuid),
        Role::User,
        vec![ContentBlock::Text {
            text: arguments.instruction,
        }],
    );
    match runtime
        .create_project_lead_work(
            CreateWorkInput {
                command_id,
                task,
                scope,
                title: arguments.title,
                outcome: arguments.outcome,
                done_condition: arguments.done_condition,
                first_obligation: obligation,
                owner: arguments.owner,
                source_revision: None,
            },
            vec![message],
            context.run.run,
            context.run.owner,
            WakeId::from_uuid(call_uuid),
        )
        .await
    {
        Ok(_) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Delegated work {task} to seat {}.", arguments.owner),
            }],
        },
        Err(error) => command_failure(error),
    }
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_delegation".into(),
        message: "delegation needs a title, outcome, completion condition, authored instruction, and project seat".into(),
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
                code: "delegation_rejected".into(),
                message: "delegation was rejected; verify the project seat and work scope".into(),
            }
        }
        _ => ToolOutcome::Unknown {
            reason: "delegation outcome is uncertain; read project work before retrying".into(),
        },
    }
}
