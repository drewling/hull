use hull_core::{
    Actor, CommandId, ContentBlock, ContentHash, MAX_TODO_PLAN_SERIALIZED_BYTES, Message, TodoItem,
    TodoPlan, TodoPlanContent, ToolCall, ToolOutcome, ToolSchema,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::{
    DecisionReadContext, Runtime, RuntimeError,
    tools::{
        RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration, tool_error,
    },
};

const TOOL_NAME: &str = "todo";

impl Runtime {
    pub(super) async fn unfinished_todo_nudge(
        &self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) -> Result<Option<Message>, RuntimeError> {
        let plan = self
            .store_call(move |store| {
                store.get_seat_todo_plan(Actor::Seat(seat), &[], project, seat)
            })
            .await?;
        Ok(crate::todo_nudge::unfinished_plan_nudge(&plan))
    }

    /// Reads a seat's saved todo plan for a project authorized by the local host.
    ///
    /// The project allowlist must be derived by the app or CLI from the current local user's
    /// project access. This method is a host-facing oversight API. Provider tools cannot supply
    /// this context or select another seat through the seat-scoped todo tool.
    ///
    /// # Errors
    /// Returns an authorization or Store error if the project is outside the host context, the
    /// seat does not belong to the project, persisted data is malformed, or Runtime is shutting
    /// down.
    pub async fn seat_todo_plan_for_user(
        &self,
        context: &DecisionReadContext,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) -> Result<hull_core::TodoPlan, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let authorized_projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.get_seat_todo_plan(Actor::User, &authorized_projects, project, seat)
        })
        .await
    }

    pub(super) async fn seat_todo_plan_for_project_lead(
        &self,
        run: hull_core::RunId,
        owner: hull_core::SeatId,
        project: hull_core::ProjectId,
        target_seat: hull_core::SeatId,
    ) -> Result<hull_core::TodoPlan, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.get_seat_todo_plan_for_project_lead(run, owner, project, target_seat)
        })
        .await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoArguments {
    action: String,
    expected_revision: Option<u64>,
    items: Option<Vec<TodoItem>>,
}

#[derive(Debug, Serialize)]
struct TodoPlanView<'a> {
    #[serde(flatten)]
    plan: &'a TodoPlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved: Option<bool>,
}

struct TodoTool {
    store: Arc<Mutex<Option<Store>>>,
    store_workers: tokio_util::task::TaskTracker,
    changes: tokio::sync::broadcast::Sender<crate::RuntimeChange>,
    schema: ToolSchema,
}

pub(super) fn tool_registration(
    store: Arc<Mutex<Option<Store>>>,
    store_workers: tokio_util::task::TaskTracker,
    changes: tokio::sync::broadcast::Sender<crate::RuntimeChange>,
) -> Result<ToolRegistration, RuntimeError> {
    let schema_value = json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["read", "replace"]},
            "expected_revision": {"type": ["integer", "null"]},
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "A UUID string. Preserve item IDs returned by todo read when replacing the plan."
                        },
                        "title": {"type": "string"},
                        "status": {
                            "type": "string",
                            "enum": ["pending", "in_progress", "completed", "cancelled"]
                        },
                        "blocked_reason": {"type": ["string", "null"]}
                    },
                    "required": ["id", "title", "status"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["action"],
        "additionalProperties": false
    });
    let schema_hash = ContentHash::sha256(
        &serde_json::to_vec(&schema_value).map_err(|_| RuntimeError::InvalidToolRegistration)?,
    );
    Ok(ToolRegistration::new(Arc::new(TodoTool {
        store,
        store_workers,
        changes,
        schema: ToolSchema {
            name: TOOL_NAME.to_owned(),
            version: 1,
            schema: schema_value,
            schema_hash,
        },
    })))
}

impl RuntimeTool for TodoTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        self.invoke_inner(context, call, cancellation)
    }
}

impl TodoTool {
    fn invoke_inner(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        let store = match self.store.lock() {
            Ok(store) if store.is_some() => Some(self.store.clone()),
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(error = %error, "todo tool store mutex is poisoned");
                None
            }
        };
        let store_workers = self.store_workers.clone();
        let changes = self.changes.clone();
        Box::pin(async move {
            let Some(store) = store else {
                return Ok(tool_error(
                    "runtime_unavailable",
                    "The todo store is no longer available.",
                ));
            };
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            let parsed = serde_json::from_value::<TodoArguments>(call.arguments().clone());
            let Ok(arguments) = parsed else {
                if has_invalid_todo_item_id(call.arguments()) {
                    return Ok(tool_error(
                        "invalid_todo_item_id",
                        "Todo item IDs must be UUID strings. Preserve IDs returned by todo read when replacing a plan.",
                    ));
                }
                return Ok(tool_error(
                    "invalid_arguments",
                    "Todo arguments are invalid.",
                ));
            };
            execute_todo_action(
                (store_workers, store, changes),
                context,
                call,
                arguments,
                cancellation,
            )
            .await
        })
    }
}

fn has_invalid_todo_item_id(arguments: &Value) -> bool {
    arguments.get("action").and_then(Value::as_str) == Some("replace")
        && arguments
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("id").is_some_and(|id| {
                        serde_json::from_value::<hull_core::TodoItemId>(id.clone()).is_err()
                    })
                })
            })
}

async fn execute_todo_action(
    services: (
        tokio_util::task::TaskTracker,
        Arc<Mutex<Option<Store>>>,
        tokio::sync::broadcast::Sender<crate::RuntimeChange>,
    ),
    context: ToolExecutionContext,
    call: ToolCall,
    arguments: TodoArguments,
    cancellation: CancellationToken,
) -> Result<ToolOutcome, ToolFailure> {
    let (store_workers, store, changes) = services;
    let Some(project) = context.run.project() else {
        return Ok(crate::tools::no_project());
    };
    let run = context.run.run;
    let seat = context.run.owner;
    let actor = Actor::Seat(seat);
    let is_replace = arguments.action == "replace";
    let result = match arguments.action.as_str() {
        "read" => {
            if arguments.expected_revision.is_some() || arguments.items.is_some() {
                return Ok(tool_error(
                    "invalid_arguments",
                    "Reading a todo plan accepts only its action.",
                ));
            }
            run_todo_store_call(store_workers, store, cancellation, move |store: Store| {
                store
                    .get_seat_todo_plan(actor, &[], project, seat)
                    .map_err(RuntimeError::Store)
            })
            .await
        }
        "replace" => {
            let (Some(expected_revision), Some(items)) =
                (arguments.expected_revision, arguments.items)
            else {
                return Ok(tool_error(
                    "invalid_arguments",
                    "Replacing a todo plan requires its revision and items.",
                ));
            };
            let input = ReplaceSeatTodoPlanInput {
                command_id: CommandId::from_uuid(call.id().as_uuid()),
                project,
                seat,
                run,
                actor,
                owner: seat,
                expected_revision,
                content: TodoPlanContent { items },
            };
            run_todo_store_call(store_workers, store, cancellation, move |store: Store| {
                let plan = store
                    .replace_seat_todo_plan(input)
                    .map_err(RuntimeError::Store)?;
                drop(changes.send(crate::RuntimeChange::Data {
                    project: Some(project),
                    decision: None,
                }));
                Ok(plan)
            })
            .await
        }
        _ => {
            return Ok(tool_error(
                "invalid_action",
                "Todo action is not supported.",
            ));
        }
    };
    match result {
        TodoStoreCall::Cancelled => Ok(ToolOutcome::Cancelled),
        TodoStoreCall::Completed(Err(RuntimeError::ShuttingDown)) => Ok(tool_error(
            "runtime_unavailable",
            "The todo store is no longer available.",
        )),
        TodoStoreCall::Completed(Err(RuntimeError::Store(error))) => Ok(store_error(&error)),
        TodoStoreCall::Completed(Err(_)) => Err(ToolFailure),
        TodoStoreCall::Completed(Ok(plan)) => {
            let view = TodoPlanView {
                plan: &plan,
                saved: is_replace.then_some(true),
            };
            match serde_json::to_string(&view) {
                Ok(text) => Ok(ToolOutcome::Success {
                    content: vec![ContentBlock::Text { text }],
                }),
                Err(_) => Err(ToolFailure),
            }
        }
    }
}

enum TodoStoreCall<T> {
    Cancelled,
    Completed(Result<T, RuntimeError>),
}

async fn run_todo_store_call<T, F>(
    store_workers: tokio_util::task::TaskTracker,
    store: Arc<Mutex<Option<Store>>>,
    cancellation: CancellationToken,
    operation: F,
) -> TodoStoreCall<T>
where
    T: Send + 'static,
    F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
{
    if cancellation.is_cancelled() {
        return TodoStoreCall::Cancelled;
    }
    let worker_cancellation = cancellation.clone();
    let result = crate::store_workers::call(&store_workers, store, move |store| {
        if worker_cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
        }
        operation(store)
    })
    .await;
    if cancellation.is_cancelled() {
        TodoStoreCall::Cancelled
    } else {
        TodoStoreCall::Completed(result)
    }
}

fn store_error(error: &StoreError) -> ToolOutcome {
    if matches!(error, StoreError::TodoPlanTooLarge) {
        return tool_error(
            "todo_plan_too_large",
            format!(
                "The saved todo plan exceeds the {MAX_TODO_PLAN_SERIALIZED_BYTES}-byte safety limit."
            ),
        );
    }
    if error.is_kind(&StoreError::InvalidTodoPlan) {
        let message = std::error::Error::source(error)
            .and_then(|source| source.downcast_ref::<hull_core::TodoPlanError>())
            .map_or_else(
                || "The resulting todo plan is invalid.".to_owned(),
                ToString::to_string,
            );
        return tool_error("invalid_todo_plan", &message);
    }
    match error {
        StoreError::RevisionConflict => tool_error(
            "revision_conflict",
            "The todo plan changed. Read it again before replacing it.",
        ),
        StoreError::TodoNotAuthorized => {
            tool_error("not_authorized", "This seat cannot update that todo plan.")
        }
        _ => tool_error("todo_store_failed", "The todo plan could not be saved."),
    }
}

#[cfg(test)]
mod tests;
