use hull_core::{
    Actor, CommandId, ContentBlock, ContentHash, MAX_TODO_PLAN_SERIALIZED_BYTES, Message,
    OwnerFence, ProjectId, SeatId, TodoItem, TodoPlan, TodoPlanContent, ToolCall, ToolOutcome,
    ToolSchema,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::{
    DecisionReadContext, Runtime, RuntimeError,
    tools::{RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration},
};

use crate::todo_nudge::SAVED_PLAN_ITEM_WINDOW;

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
        fence: OwnerFence,
        project: hull_core::ProjectId,
        target_seat: hull_core::SeatId,
    ) -> Result<hull_core::TodoPlan, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.get_seat_todo_plan_for_project_lead(run, fence, project, target_seat)
        })
        .await
    }

    /// Reads multiple saved plans for a project authorized by the local host.
    ///
    /// Results are returned in the same order as `seats`; membership or malformed-plan errors
    /// remain scoped to the corresponding seat. Provider tools cannot supply this context or
    /// choose the target seats through the seat-scoped todo tool.
    ///
    /// # Errors
    /// Returns an authorization, Store, or shutdown error if the project is outside the host
    /// context or the batch read cannot be completed. Individual seat errors are returned in the
    /// result entries.
    pub async fn seat_todo_plans_for_user(
        &self,
        context: &DecisionReadContext,
        project: hull_core::ProjectId,
        seats: &[hull_core::SeatId],
    ) -> Result<Vec<Result<hull_core::TodoPlan, RuntimeError>>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let authorized_projects = context.authorized_projects.clone();
        let seats = seats.to_vec();
        self.store_call(move |store| {
            let plans =
                store.get_seat_todo_plans_for_user(&authorized_projects, project, &seats)?;
            Ok(plans
                .into_iter()
                .map(|plan| plan.map_err(RuntimeError::Store))
                .collect())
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
    cursor: Option<TodoReadCursor>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct TodoReadCursor {
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    offset: usize,
}

#[derive(Debug, Serialize)]
struct TodoPlanPage {
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    offset: usize,
    items: Vec<TodoItem>,
    next_cursor: Option<TodoReadCursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TodoReadPageError {
    CursorScope,
    StaleCursor,
    InvalidOffset,
}

struct TodoTool {
    store: Arc<Mutex<Option<Store>>>,
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
    schema: ToolSchema,
}

pub(super) fn tool_registration(
    store: Arc<Mutex<Option<Store>>>,
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
) -> Result<ToolRegistration, RuntimeError> {
    let schema_value = json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["read", "read_page", "replace"]},
            "expected_revision": {"type": ["integer", "null"]},
            "cursor": {
                "type": ["object", "null"],
                "properties": {
                    "project": {"type": "string"},
                    "seat": {"type": "string"},
                    "revision": {"type": "integer"},
                    "offset": {"type": "integer"}
                },
                "required": ["project", "seat", "revision", "offset"],
                "additionalProperties": false
            },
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
        self.invoke_inner(context, call, cancellation, None)
    }

    fn invoke_with_project_operation(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
        operation_ref: hull_store::ProjectOperationRef,
    ) -> ToolFuture<'_> {
        self.invoke_inner(context, call, cancellation, Some(operation_ref))
    }
}

impl TodoTool {
    fn invoke_inner(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
        project_operation: Option<hull_store::ProjectOperationRef>,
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
                store_workers,
                store,
                project_operation,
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
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
    store: Arc<Mutex<Option<Store>>>,
    project_operation: Option<hull_store::ProjectOperationRef>,
    context: ToolExecutionContext,
    call: ToolCall,
    arguments: TodoArguments,
    cancellation: CancellationToken,
) -> Result<ToolOutcome, ToolFailure> {
    let project = context.run.scope.project();
    let run = context.run.run;
    let seat = context.run.owner.seat;
    let actor = Actor::Seat(seat);
    let is_page_read = arguments.action == "read_page";
    let is_replace = arguments.action == "replace";
    let page_cursor = arguments.cursor;
    let result = match arguments.action.as_str() {
        "read" | "read_page" => {
            if arguments.action == "read" && arguments.cursor.is_some() {
                return Ok(tool_error(
                    "invalid_arguments",
                    "A todo read cursor can only be used with the read_page action.",
                ));
            }
            if arguments.action == "read_page"
                && (arguments.expected_revision.is_some() || arguments.items.is_some())
            {
                return Ok(tool_error(
                    "invalid_arguments",
                    "A paged todo read accepts only its action and optional continuation cursor.",
                ));
            }
            run_todo_store_call(
                store_workers,
                store,
                project_operation.clone(),
                run,
                cancellation,
                move |store: Store| {
                    store
                        .get_seat_todo_plan(actor, &[], project, seat)
                        .map_err(RuntimeError::Store)
                },
            )
            .await
        }
        "replace" => {
            if arguments.cursor.is_some() {
                return Ok(tool_error(
                    "invalid_arguments",
                    "A todo read cursor cannot be used to replace a plan.",
                ));
            }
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
                fence: OwnerFence::new(seat, context.run.owner.generation),
                expected_revision,
                content: TodoPlanContent { items },
            };
            run_todo_store_call(
                store_workers,
                store,
                project_operation,
                run,
                cancellation,
                move |store: Store| {
                    store
                        .replace_seat_todo_plan(input)
                        .map(|commit| commit.plan)
                        .map_err(RuntimeError::Store)
                },
            )
            .await
        }
        _ => {
            return Ok(tool_error(
                "invalid_action",
                "Todo action is not supported.",
            ));
        }
    };
    let result = match result {
        TodoStoreCall::Cancelled => return Ok(ToolOutcome::Cancelled),
        TodoStoreCall::Completed(result) => result,
    };
    todo_store_call_outcome(result, is_page_read, is_replace, project, seat, page_cursor)
}

fn todo_store_call_outcome(
    result: Result<TodoPlan, RuntimeError>,
    is_page_read: bool,
    is_replace: bool,
    project: ProjectId,
    seat: SeatId,
    page_cursor: Option<TodoReadCursor>,
) -> Result<ToolOutcome, ToolFailure> {
    match result {
        Err(RuntimeError::ShuttingDown) => Ok(tool_error(
            "runtime_unavailable",
            "The todo store is no longer available.",
        )),
        Err(RuntimeError::Store(error)) => Ok(store_error(&error)),
        Err(_) => Err(ToolFailure),
        Ok(plan) if is_page_read => match todo_plan_page(&plan, project, seat, page_cursor) {
            Ok(page) => match serde_json::to_string(&page) {
                Ok(text) => Ok(ToolOutcome::Success {
                    content: vec![ContentBlock::Text { text }],
                }),
                Err(_) => Err(ToolFailure),
            },
            Err(TodoReadPageError::CursorScope | TodoReadPageError::InvalidOffset) => {
                Ok(tool_error(
                    "invalid_cursor",
                    "The todo page cursor does not match this seat or page range.",
                ))
            }
            Err(TodoReadPageError::StaleCursor) => Ok(tool_error(
                "revision_conflict",
                "The todo plan changed. Restart the paged read from its first page.",
            )),
        },
        Ok(plan) => {
            let mut page = match todo_plan_page(&plan, project, seat, None) {
                Ok(page) => page,
                Err(_) if is_replace => {
                    return Ok(ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: "Todo plan saved successfully. Use todo read_page with a null cursor to inspect it.".to_owned(),
                        }],
                    });
                }
                Err(TodoReadPageError::CursorScope | TodoReadPageError::InvalidOffset) => {
                    return Ok(tool_error(
                        "invalid_cursor",
                        "The todo page cursor does not match this seat or page range.",
                    ));
                }
                Err(TodoReadPageError::StaleCursor) => {
                    return Ok(tool_error(
                        "revision_conflict",
                        "The todo plan changed. Restart the paged read from its first page.",
                    ));
                }
            };
            if is_replace {
                page.saved = Some(true);
            }
            match serde_json::to_string(&page) {
                Ok(text) => Ok(ToolOutcome::Success {
                    content: vec![ContentBlock::Text { text }],
                }),
                Err(_) if is_replace => Ok(ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: "Todo plan saved successfully. Use todo read_page with a null cursor to inspect it.".to_owned(),
                    }],
                }),
                Err(_) => Err(ToolFailure),
            }
        }
    }
}

fn todo_plan_page(
    plan: &TodoPlan,
    project: ProjectId,
    seat: SeatId,
    cursor: Option<TodoReadCursor>,
) -> Result<TodoPlanPage, TodoReadPageError> {
    let offset = match cursor {
        Some(cursor) if cursor.project != project || cursor.seat != seat => {
            return Err(TodoReadPageError::CursorScope);
        }
        Some(cursor) if cursor.revision != plan.revision => {
            return Err(TodoReadPageError::StaleCursor);
        }
        Some(cursor) => cursor.offset,
        None => 0,
    };
    if offset > plan.items.len() {
        return Err(TodoReadPageError::InvalidOffset);
    }

    let end = offset
        .saturating_add(SAVED_PLAN_ITEM_WINDOW)
        .min(plan.items.len());
    let next_cursor = (end < plan.items.len()).then_some(TodoReadCursor {
        project,
        seat,
        revision: plan.revision,
        offset: end,
    });
    Ok(TodoPlanPage {
        project,
        seat,
        revision: plan.revision,
        offset,
        items: plan.items[offset..end].to_vec(),
        next_cursor,
        saved: None,
    })
}

enum TodoStoreCall<T> {
    Cancelled,
    Completed(Result<T, RuntimeError>),
}

async fn run_todo_store_call<T, F>(
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
    store: Arc<Mutex<Option<Store>>>,
    project_operation: Option<hull_store::ProjectOperationRef>,
    run: hull_core::RunId,
    cancellation: CancellationToken,
    operation: F,
) -> TodoStoreCall<T>
where
    T: Send + 'static,
    F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
{
    tokio::select! {
        () = cancellation.cancelled() => TodoStoreCall::Cancelled,
        result = async {
            match project_operation {
                Some(project_operation) => store_workers.call_for_run(
                    store,
                    project_operation,
                    run,
                    operation,
                ).await,
                None => store_workers.call(store, operation).await,
            }
        } => TodoStoreCall::Completed(result),
    }
}

fn tool_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn store_error(error: &StoreError) -> ToolOutcome {
    if matches!(error, StoreError::TodoPlanTooLarge) {
        return tool_error(
            "todo_plan_too_large",
            &format!(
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
mod tests {
    use super::*;
    use crate::{ProviderRegistration, Runtime, RuntimeCommand, SeatTurnLimit};
    use futures_util::stream;
    use hull_core::{
        AttemptId, ContentBlock, EffectId, Generation, Message, MessageId, OwnerFence, ProjectId,
        ProjectRelativePath, Role, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
        TodoItemId, TodoPlan, TodoStatus, ToolCallId,
    };
    use hull_providers::{
        Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
        ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
    };
    use serde_json::Value;
    use std::{
        collections::BTreeSet,
        io,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone)]
    struct TraceBuffer(Arc<Mutex<Vec<u8>>>);

    impl io::Write for TraceBuffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| io::Error::other("trace buffer mutex is poisoned"))?
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for TraceBuffer {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    #[test]
    fn poisoned_todo_store_lock_is_logged_without_exposing_diagnostics_to_tool_output() {
        let store = Arc::new(Mutex::new(None));
        let store_for_poison = store.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = store_for_poison.lock().unwrap();
                panic!("test poison");
            })
            .join()
            .is_err()
        );

        let registration = tool_registration(
            store,
            Arc::new(crate::store_workers::StoreWorkerPool::new(
                crate::STORE_CONCURRENCY,
            )),
        )
        .unwrap();
        let crate::tools::ToolBackend::Host(tool) = registration.backend else {
            panic!("todo registration must use the Runtime tool backend");
        };
        let project = ProjectId::new();
        let seat = SeatId::new();
        let context = crate::tools::ToolExecutionContext {
            run: RunContext::new(
                RunId::new(),
                TaskId::new(),
                Scope::new(project, None, None).unwrap(),
                OwnerFence::new(seat, Generation::new(1).unwrap()),
                Vec::new(),
            ),
            attempt: AttemptId::new(),
            effect: EffectId::new(),
        };
        let call = ToolCall::new(ToolCallId::new(), TOOL_NAME, json!({"action": "read"})).unwrap();
        let trace_bytes = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .without_time()
            .with_writer(TraceBuffer(trace_bytes.clone()))
            .finish();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        let outcome = tracing::subscriber::with_default(subscriber, || {
            executor.block_on(tool.invoke(context, call, CancellationToken::new()))
        })
        .unwrap();

        assert!(matches!(
            outcome,
            ToolOutcome::Error { ref code, ref message }
                if code == "runtime_unavailable"
                    && message == "The todo store is no longer available."
        ));
        let diagnostics = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
        assert!(diagnostics.contains("todo tool store mutex is poisoned"));
        assert!(diagnostics.contains("error=poisoned lock"));
        assert!(!diagnostics.contains("test poison"));
    }

    #[tokio::test]
    async fn todo_replace_explains_uuid_format_for_plain_string_item_ids() {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Some(
            Store::open(root.path().join("store.sqlite")).unwrap(),
        )));
        let registration = tool_registration(
            store,
            Arc::new(crate::store_workers::StoreWorkerPool::new(
                crate::STORE_CONCURRENCY,
            )),
        )
        .unwrap();
        let crate::tools::ToolBackend::Host(tool) = registration.backend else {
            panic!("todo registration must use the Runtime tool backend");
        };
        let id_description =
            tool.schema().schema["properties"]["items"]["items"]["properties"]["id"]["description"]
                .as_str()
                .expect("todo item ID has a schema description");
        assert!(id_description.contains("UUID string"));
        assert!(id_description.contains("Preserve item IDs"));

        let project = ProjectId::new();
        let seat = SeatId::new();
        let context = crate::tools::ToolExecutionContext {
            run: RunContext::new(
                RunId::new(),
                TaskId::new(),
                Scope::new(project, None, None).unwrap(),
                OwnerFence::new(seat, Generation::new(1).unwrap()),
                Vec::new(),
            ),
            attempt: AttemptId::new(),
            effect: EffectId::new(),
        };
        let call = ToolCall::new(
            ToolCallId::new(),
            TOOL_NAME,
            json!({
                "action": "replace",
                "expected_revision": 0,
                "items": [{"id":"1","title":"First step","status":"in_progress"}]
            }),
        )
        .unwrap();

        let outcome = tool
            .invoke(context, call, CancellationToken::new())
            .await
            .unwrap();

        assert!(matches!(
            outcome,
            ToolOutcome::Error { ref code, ref message }
                if code == "invalid_todo_item_id"
                    && message.contains("UUID strings")
                    && message.contains("todo read")
        ));
    }

    #[test]
    fn todo_pages_cover_the_saved_plan_and_reject_foreign_or_stale_cursors() {
        let project = ProjectId::new();
        let seat = SeatId::new();
        let items = (0..101)
            .map(|index| TodoItem {
                id: TodoItemId::new(),
                title: format!("Saved step {index}"),
                status: if index == 0 {
                    TodoStatus::InProgress
                } else {
                    TodoStatus::Pending
                },
                blocked_reason: None,
            })
            .collect::<Vec<_>>();
        let plan = TodoPlan {
            project,
            seat,
            revision: 7,
            items,
        };
        let expected_ids = plan
            .items
            .iter()
            .map(|item| item.id.to_string())
            .collect::<Vec<_>>();

        let first_page = todo_plan_page(&plan, project, seat, None).unwrap();
        assert_eq!(first_page.items.len(), SAVED_PLAN_ITEM_WINDOW);
        assert_eq!(first_page.offset, 0);
        let encoded = serde_json::to_value(&first_page).unwrap();
        assert_eq!(encoded["revision"], 7);
        assert_eq!(
            encoded["items"].as_array().unwrap().len(),
            SAVED_PLAN_ITEM_WINDOW
        );
        let first_cursor = first_page.next_cursor.unwrap();

        let mut seen_ids = first_page
            .items
            .iter()
            .map(|item| item.id.to_string())
            .collect::<Vec<_>>();
        let mut cursor = Some(first_cursor);
        while let Some(next_cursor) = cursor {
            let page = todo_plan_page(&plan, project, seat, Some(next_cursor)).unwrap();
            assert_eq!(page.offset, seen_ids.len());
            assert!(page.items.len() <= SAVED_PLAN_ITEM_WINDOW);
            seen_ids.extend(page.items.iter().map(|item| item.id.to_string()));
            cursor = page.next_cursor;
        }
        assert_eq!(seen_ids, expected_ids);

        let changed_plan = TodoPlan {
            revision: plan.revision + 1,
            ..plan.clone()
        };
        assert!(matches!(
            todo_plan_page(&changed_plan, project, seat, Some(first_cursor)),
            Err(TodoReadPageError::StaleCursor)
        ));

        let foreign_cursor = TodoReadCursor {
            seat: SeatId::new(),
            ..first_cursor
        };
        assert!(matches!(
            todo_plan_page(&plan, project, seat, Some(foreign_cursor)),
            Err(TodoReadPageError::CursorScope)
        ));
    }

    #[test]
    fn oversized_saved_plan_has_a_specific_provider_error() {
        match store_error(&StoreError::TodoPlanTooLarge) {
            ToolOutcome::Error { code, message } => {
                assert_eq!(code, "todo_plan_too_large");
                assert!(message.contains(&MAX_TODO_PLAN_SERIALIZED_BYTES.to_string()));
            }
            _ => panic!("oversized saved plans must return a visible tool error"),
        }
    }

    #[test]
    fn invalid_active_todo_count_explains_the_rule_to_the_model() {
        let error = StoreError::caused(
            StoreError::InvalidTodoPlan,
            hull_core::TodoPlanError::InvalidActiveItemCount { found: 2 },
        );

        match store_error(&error) {
            ToolOutcome::Error { code, message } => {
                assert_eq!(code, "invalid_todo_plan");
                assert_eq!(
                    message,
                    "an unfinished todo plan must have exactly one item in_progress, found 2"
                );
            }
            _ => panic!("invalid todo plans must return a useful tool error"),
        }
    }

    #[tokio::test]
    async fn todo_store_calls_share_bounded_workers_and_drain_after_cancellation() {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Some(
            Store::open(root.path().join("store.sqlite")).unwrap(),
        )));
        let workers = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first_workers = workers.clone();
        let first_store = store.clone();
        let first = tokio::spawn(async move {
            run_todo_store_call(
                first_workers,
                first_store,
                None,
                RunId::new(),
                CancellationToken::new(),
                move |_store| {
                    started_tx
                        .send(())
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                    release_rx
                        .recv()
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                    Ok(())
                },
            )
            .await
        });
        tokio::task::spawn_blocking(move || started_rx.recv())
            .await
            .unwrap()
            .unwrap();

        let second_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second_started_in_worker = second_started.clone();
        let cancellation = CancellationToken::new();
        let second = tokio::spawn(run_todo_store_call(
            workers.clone(),
            store,
            None,
            RunId::new(),
            cancellation.clone(),
            move |_store| {
                second_started_in_worker.store(true, Ordering::Release);
                Ok(())
            },
        ));
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while workers.in_flight() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        cancellation.cancel();
        assert!(matches!(second.await.unwrap(), TodoStoreCall::Cancelled));
        assert!(!second_started.load(Ordering::Acquire));
        assert_eq!(workers.in_flight(), 1);

        let drain_workers = workers.clone();
        let drain = tokio::spawn(async move { drain_workers.wait_for_idle().await });
        tokio::task::yield_now().await;
        assert!(
            !drain.is_finished(),
            "drain must wait for the active Store worker"
        );
        release_tx.send(()).unwrap();
        assert!(matches!(
            first.await.unwrap(),
            TodoStoreCall::Completed(Ok(()))
        ));
        drain.await.unwrap();
        assert_eq!(workers.in_flight(), 0);
    }

    #[tokio::test]
    async fn cancelled_started_todo_store_call_stays_project_gated_until_drain() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Todo cancellation")
            .unwrap();
        let operation_permit = store.begin_project_operation(project).unwrap();
        let project_operation = operation_permit.as_ref();
        let store = Arc::new(Mutex::new(Some(store)));
        let workers = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let cancellation = CancellationToken::new();
        let waiting_cancellation = cancellation.clone();
        let run = RunId::new();
        let first = tokio::spawn(run_todo_store_call(
            workers.clone(),
            store.clone(),
            Some(project_operation),
            run,
            waiting_cancellation,
            move |_store| {
                started_tx
                    .send(())
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                release_rx
                    .recv()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                Ok(())
            },
        ));
        tokio::task::spawn_blocking(move || started_rx.recv())
            .await
            .unwrap()
            .unwrap();

        cancellation.cancel();
        assert!(matches!(first.await.unwrap(), TodoStoreCall::Cancelled));
        assert_eq!(workers.in_flight(), 1);

        let permit_store = store.lock().unwrap().as_ref().unwrap().clone();
        assert!(matches!(
            operation_permit.complete_rejected_run_admission(&permit_store, run, AttemptId::new()),
            Err(StoreError::OperationNotQuiescent)
        ));
        assert!(matches!(
            permit_store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));

        let drain_workers = workers.clone();
        let drain = tokio::spawn(async move { drain_workers.wait_for_idle().await });
        tokio::task::yield_now().await;
        assert!(
            !drain.is_finished(),
            "drain must wait for the detached worker"
        );
        release_tx.send(()).unwrap();
        drain.await.unwrap();
        assert_eq!(workers.in_flight(), 0);
        assert!(matches!(
            permit_store.begin_project_recovery(project),
            Ok(crate::RecoveryStart::Lease(_))
        ));
    }

    #[tokio::test]
    async fn queued_store_call_cannot_enter_after_project_recovery_closes_admission() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Queued recovery")
            .unwrap();
        let operation_permit = store.begin_project_operation(project).unwrap();
        let project_operation = operation_permit.as_ref();
        let store_handle = Arc::new(Mutex::new(Some(store.clone())));
        let workers = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first_workers = workers.clone();
        let first_store = store_handle.clone();
        let first = tokio::spawn(async move {
            first_workers
                .call(first_store, move |_store| {
                    started_tx
                        .send(())
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                    release_rx
                        .recv()
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                    Ok(())
                })
                .await
        });
        tokio::task::spawn_blocking(move || started_rx.recv())
            .await
            .unwrap()
            .unwrap();

        let mutation_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mutation_started_in_worker = mutation_started.clone();
        let queued_workers = workers.clone();
        let queued_store = store_handle.clone();
        let queued = tokio::spawn(async move {
            queued_workers
                .call_for_run(
                    queued_store,
                    project_operation,
                    RunId::new(),
                    move |_store| {
                        mutation_started_in_worker.store(true, Ordering::Release);
                        Ok(())
                    },
                )
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while workers.in_flight() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        drop(operation_permit);
        let recovery = match store.begin_project_recovery(project).unwrap() {
            crate::RecoveryStart::Lease(recovery) => recovery,
            crate::RecoveryStart::AlreadyReady => {
                panic!("abandoned operation must close admission")
            }
        };
        release_tx.send(()).unwrap();
        assert!(matches!(first.await.unwrap(), Ok(())));
        assert!(matches!(
            queued.await.unwrap(),
            Err(RuntimeError::Store(StoreError::InvalidOperationPermit))
        ));
        assert!(
            !mutation_started.load(Ordering::Acquire),
            "a Store mutation must not run after recovery wins admission"
        );
        drop(recovery);
        assert_eq!(workers.in_flight(), 0);
    }

    type ObservedRequests = Arc<Mutex<Vec<Vec<(Role, Vec<String>)>>>>;

    struct TodoToolProvider {
        calls: AtomicUsize,
        observed_outcomes: Arc<std::sync::Mutex<Vec<ToolOutcome>>>,
        observed_messages: ObservedRequests,
        items: Vec<TodoItem>,
        finish_after_nudge: bool,
        follow_read_pages: bool,
        observed_page_ids: Arc<Mutex<Vec<String>>>,
        read_page_calls: Arc<AtomicUsize>,
        block_second_call: Option<Arc<tokio::sync::Notify>>,
    }

    fn todo_replace_response(
        call_id: &str,
        expected_revision: u64,
        items: &[TodoItem],
    ) -> ProviderStream {
        let provider_call_id = hull_core::ProviderCallId::new(call_id).unwrap();
        let arguments = json!({
            "action": "replace",
            "expected_revision": expected_revision,
            "items": items
        });
        let events = vec![
            Ok(ProviderEvent::ToolCallStarted {
                index: 0,
                provider_call_id: provider_call_id.clone(),
                name: TOOL_NAME.to_owned(),
            }),
            Ok(ProviderEvent::ToolCallArgumentsDelta {
                index: 0,
                fragment: serde_json::to_string(&arguments).unwrap(),
            }),
            Ok(ProviderEvent::ToolCallComplete {
                index: 0,
                provider_call_id,
                name: TOOL_NAME.to_owned(),
                arguments,
            }),
            Ok(ProviderEvent::Completed),
        ];
        Box::pin(stream::iter(events)) as ProviderStream
    }

    fn todo_read_page_response(call_id: &str, cursor: Option<Value>) -> ProviderStream {
        let provider_call_id = hull_core::ProviderCallId::new(call_id).unwrap();
        let arguments = json!({
            "action": "read_page",
            "cursor": cursor.unwrap_or(Value::Null)
        });
        let events = vec![
            Ok(ProviderEvent::ToolCallStarted {
                index: 0,
                provider_call_id: provider_call_id.clone(),
                name: TOOL_NAME.to_owned(),
            }),
            Ok(ProviderEvent::ToolCallArgumentsDelta {
                index: 0,
                fragment: serde_json::to_string(&arguments).unwrap(),
            }),
            Ok(ProviderEvent::ToolCallComplete {
                index: 0,
                provider_call_id,
                name: TOOL_NAME.to_owned(),
                arguments,
            }),
            Ok(ProviderEvent::Completed),
        ];
        Box::pin(stream::iter(events)) as ProviderStream
    }

    fn latest_todo_page(request: &ProviderRequest) -> Option<Value> {
        for message in request.messages().iter().rev() {
            for block in message.content().iter().rev() {
                let ContentBlock::ToolResult(result) = block else {
                    continue;
                };
                let ToolOutcome::Success { content } = result.outcome() else {
                    continue;
                };
                for block in content.iter().rev() {
                    let ContentBlock::Text { text } = block else {
                        continue;
                    };
                    let Ok(value) = serde_json::from_str::<Value>(text) else {
                        continue;
                    };
                    if value.get("items").is_some()
                        && value.get("offset").is_some()
                        && value.get("next_cursor").is_some()
                    {
                        return Some(value);
                    }
                }
            }
        }
        None
    }

    impl Provider for TodoToolProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect()
        }

        fn stream(
            &self,
            request: ProviderRequest,
            cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
            let messages = request
                .messages()
                .iter()
                .map(|message| {
                    let text = message
                        .content()
                        .iter()
                        .filter_map(|block| match block {
                            ContentBlock::Text { text } => Some(text.clone()),
                            _ => None,
                        })
                        .collect();
                    (message.role(), text)
                })
                .collect();
            self.observed_messages.lock().unwrap().push(messages);
            if call_number == 0 {
                assert!(request.tools().iter().any(|tool| tool.name == TOOL_NAME));
                let items = self.items.clone();
                Box::pin(async move { Ok(todo_replace_response("todo-call", 0, &items)) })
            } else if call_number == 1 && self.finish_after_nudge {
                let items = self
                    .items
                    .iter()
                    .cloned()
                    .map(|mut item| {
                        item.status = TodoStatus::Completed;
                        item.blocked_reason = None;
                        item
                    })
                    .collect::<Vec<_>>();
                Box::pin(async move { Ok(todo_replace_response("todo-finish-call", 1, &items)) })
            } else if self.follow_read_pages {
                if let Some(page) = latest_todo_page(&request) {
                    if call_number == 1 {
                        assert_eq!(page.get("saved"), Some(&Value::Bool(true)));
                    }
                    if let Some(items) = page.get("items").and_then(Value::as_array) {
                        self.observed_page_ids.lock().unwrap().extend(
                            items
                                .iter()
                                .filter_map(|item| item.get("id").and_then(Value::as_str))
                                .map(str::to_owned),
                        );
                    }
                    if let Some(cursor) = page.get("next_cursor").filter(|value| !value.is_null()) {
                        self.read_page_calls.fetch_add(1, Ordering::SeqCst);
                        let call_id = format!("todo-page-{call_number}");
                        let cursor = cursor.clone();
                        Box::pin(async move { Ok(todo_read_page_response(&call_id, Some(cursor))) })
                    } else {
                        Box::pin(async move {
                            Ok(Box::pin(stream::iter(vec![
                                Ok(ProviderEvent::TextDelta("all todos read".to_owned())),
                                Ok(ProviderEvent::Completed),
                            ])) as ProviderStream)
                        })
                    }
                } else {
                    self.read_page_calls.fetch_add(1, Ordering::SeqCst);
                    let call_id = format!("todo-page-{call_number}");
                    Box::pin(async move { Ok(todo_read_page_response(&call_id, None)) })
                }
            } else {
                let observed_outcomes = self.observed_outcomes.clone();
                if let Some(started) = self.block_second_call.clone() {
                    return Box::pin(async move {
                        started.notify_one();
                        cancellation.cancelled().await;
                        Err(ProviderError::Cancelled)
                    });
                }
                Box::pin(async move {
                    let outcomes = request
                        .messages()
                        .iter()
                        .flat_map(Message::content)
                        .filter_map(|block| match block {
                            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                            _ => None,
                        })
                        .collect();
                    *observed_outcomes.lock().unwrap() = outcomes;
                    Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta("todo saved".to_owned())),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream)
                })
            }
        }
    }

    async fn create_todo_work(runtime: &Runtime, project: ProjectId, seat: SeatId, task: TaskId) {
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Todo test".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Todo seat".into(),
                role: "builder".into(),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "Exercise todo tool".into(),
                queue_item: hull_core::QueueItemId::new(),
                owner: seat,
            })
            .await
            .unwrap();
    }

    fn todo_runtime(root: &std::path::Path, provider: Arc<TodoToolProvider>) -> (Runtime, RouteId) {
        let route_id = RouteId::from("todo-test-route");
        let provider_id = ProviderId::from("todo-test-provider");
        let route = Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: BTreeSet::from([Capability::Streaming]).into(),
                available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
            },
        );
        let runtime = Runtime::new(
            Store::open(root.join("store.sqlite")).unwrap(),
            root.join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Todo test provider".into(),
                adapter: provider,
            }],
        )
        .unwrap();
        (runtime, route_id)
    }

    fn todo_provider(
        items: Vec<TodoItem>,
        observed_outcomes: Arc<std::sync::Mutex<Vec<ToolOutcome>>>,
        observed_messages: ObservedRequests,
        block_second_call: Option<Arc<tokio::sync::Notify>>,
    ) -> Arc<TodoToolProvider> {
        Arc::new(TodoToolProvider {
            calls: AtomicUsize::new(0),
            observed_outcomes,
            observed_messages,
            items,
            finish_after_nudge: false,
            follow_read_pages: false,
            observed_page_ids: Arc::new(Mutex::new(Vec::new())),
            read_page_calls: Arc::new(AtomicUsize::new(0)),
            block_second_call,
        })
    }

    async fn generate_todo_run(
        runtime: &Runtime,
        route: RouteId,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
        run: RunId,
    ) -> Result<(), RuntimeError> {
        generate_todo_run_with_message(
            runtime,
            route,
            project,
            seat,
            task,
            run,
            "Save this todo item",
        )
        .await
    }

    async fn generate_todo_run_with_message(
        runtime: &Runtime,
        route: RouteId,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
        run: RunId,
        user_message: &str,
    ) -> Result<(), RuntimeError> {
        runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run,
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route,
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"todo route"),
                ),
                messages: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: user_message.to_owned(),
                    }],
                )],
                effort: None,
                max_output_tokens: Some(32),
            })
            .await
            .map(|_| ())
    }

    async fn assert_host_read_is_project_scoped(
        runtime: &Runtime,
        project: ProjectId,
        seat: SeatId,
        expected: &hull_core::TodoPlan,
    ) {
        let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
        assert_eq!(
            runtime
                .seat_todo_plan_for_user(&context, project, seat)
                .await
                .unwrap(),
            *expected
        );
        let plans = runtime
            .seat_todo_plans_for_user(&context, project, &[seat])
            .await
            .unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].as_ref().unwrap(), expected);
        let unrelated = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
        assert!(matches!(
            runtime
                .seat_todo_plan_for_user(&unrelated, project, seat)
                .await,
            Err(RuntimeError::Store(StoreError::TodoNotAuthorized))
        ));
        assert!(matches!(
            runtime
                .seat_todo_plans_for_user(&unrelated, project, &[seat])
                .await,
            Err(RuntimeError::Store(StoreError::TodoNotAuthorized))
        ));
    }

    fn has_nudge_for_titles(messages: &[Vec<(Role, Vec<String>)>], titles: &[&str]) -> bool {
        messages.iter().any(|request| {
            request.iter().any(|(role, blocks)| {
                *role == Role::System
                    && blocks.iter().any(|text| {
                        titles.iter().all(|title| text.contains(title))
                            && text.to_ascii_lowercase().contains("continue")
                    })
            })
        })
    }

    fn assert_unfinished_plan_nudge(
        messages: &[Vec<(Role, Vec<String>)>],
        active_title: &str,
        pending_title: &str,
        expected_user_message: &str,
    ) {
        let is_nudge = |text: &str| {
            text.contains(active_title)
                && text.contains(pending_title)
                && text.to_ascii_lowercase().contains("continue")
                && text.to_ascii_lowercase().contains("blocker")
        };
        let nudge_requests = messages
            .iter()
            .filter(|request| {
                request.iter().any(|(role, blocks)| {
                    *role == Role::System && blocks.iter().any(|text| is_nudge(text))
                })
            })
            .count();
        assert_eq!(
            nudge_requests, 1,
            "unfinished saved work needs one harness nudge"
        );

        let request = messages
            .iter()
            .find(|request| {
                request.iter().any(|(role, blocks)| {
                    *role == Role::System && blocks.iter().any(|text| is_nudge(text))
                })
            })
            .expect("the unfinished plan nudge is present");
        let user_messages = request
            .iter()
            .filter(|(role, _)| *role == Role::User)
            .collect::<Vec<_>>();
        assert_eq!(user_messages.len(), 1, "nudge must not be a user message");
        assert!(
            user_messages
                .iter()
                .flat_map(|(_, blocks)| blocks)
                .any(|text| text == expected_user_message),
            "only the current user message is present"
        );
    }

    async fn assert_terminal_plan_does_not_nudge(status: TodoStatus) {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let title = format!("Terminal {status:?} plan");
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = todo_provider(
            vec![TodoItem {
                id: hull_core::TodoItemId::new(),
                title: title.clone(),
                status,
                blocked_reason: None,
            }],
            outcomes,
            messages.clone(),
            None,
        );
        let (runtime, route) = todo_runtime(root.path(), provider.clone());
        create_todo_work(&runtime, project, seat, task).await;
        generate_todo_run(&runtime, route, project, seat, task, RunId::new())
            .await
            .unwrap();
        assert!(
            !has_nudge_for_titles(&messages.lock().unwrap(), &[&title]),
            "finished or cancelled plans do not receive an open-todos nudge"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn missing_seat_todo_plan_fails_closed_during_generation() {
        let root = tempfile::tempdir().unwrap();
        let provider = todo_provider(
            Vec::new(),
            Arc::new(std::sync::Mutex::new(Vec::new())),
            Arc::new(std::sync::Mutex::new(Vec::new())),
            None,
        );
        let (runtime, _) = todo_runtime(root.path(), provider);

        assert!(
            runtime
                .unfinished_todo_nudge(ProjectId::new(), SeatId::new())
                .await
                .is_err()
        );

        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    async fn run_unfinished_plan_fixture() -> (
        tempfile::TempDir,
        Runtime,
        ProjectId,
        SeatId,
        TaskId,
        Arc<TodoToolProvider>,
        TodoItem,
        TodoItem,
    ) {
        run_plan_fixture(false, None).await
    }

    async fn run_plan_fixture(
        finish_after_nudge: bool,
        active_blocked_reason: Option<String>,
    ) -> (
        tempfile::TempDir,
        Runtime,
        ProjectId,
        SeatId,
        TaskId,
        Arc<TodoToolProvider>,
        TodoItem,
        TodoItem,
    ) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let active_item = TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Persist the active step".into(),
            status: TodoStatus::InProgress,
            blocked_reason: active_blocked_reason,
        };
        let pending_item = TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Verify the remaining step".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        };
        let route_id = RouteId::from("todo-test-route");
        let provider_id = ProviderId::from("todo-test-provider");
        let route = Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: BTreeSet::from([Capability::Streaming]).into(),
                available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
            },
        );
        let mut provider = todo_provider(
            vec![active_item.clone(), pending_item.clone()],
            Arc::new(std::sync::Mutex::new(Vec::new())),
            Arc::new(std::sync::Mutex::new(Vec::new())),
            None,
        );
        Arc::get_mut(&mut provider)
            .expect("the new provider has no other owners")
            .finish_after_nudge = finish_after_nudge;
        let runtime = Runtime::new(
            store,
            root.path().join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Todo test provider".into(),
                adapter: provider.clone(),
            }],
        )
        .unwrap();
        create_todo_work(&runtime, project, seat, task).await;
        let route_source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"todo route"),
        );
        runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: route_id,
                route_source,
                messages: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Save this todo item".into(),
                    }],
                )],
                effort: None,
                max_output_tokens: Some(32),
            })
            .await
            .unwrap();
        (
            root,
            runtime,
            project,
            seat,
            task,
            provider,
            active_item,
            pending_item,
        )
    }

    #[tokio::test]
    async fn unfinished_todo_plan_is_nudged_as_harness_context_before_generation_finishes() {
        let (_root, runtime, project, seat, _task, provider, active_item, pending_item) =
            run_unfinished_plan_fixture().await;
        assert!(provider.calls.load(Ordering::SeqCst) >= 2);
        let seat_plan = {
            let outcomes = provider.observed_outcomes.lock().unwrap();
            outcomes
                .iter()
                .find_map(|outcome| match outcome {
                    ToolOutcome::Success { content } => {
                        content.iter().find_map(|block| match block {
                            ContentBlock::Text { text } => {
                                serde_json::from_str::<hull_core::TodoPlan>(text).ok()
                            }
                            _ => None,
                        })
                    }
                    _ => None,
                })
                .expect("the seat receives its saved plan through the todo tool result")
        };
        let plan = runtime
            .inner
            .store
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .get_seat_todo_plan(Actor::Seat(seat), &[], project, seat)
            .unwrap();
        assert_eq!(plan.revision, 1);
        assert_eq!(plan.items, vec![active_item.clone(), pending_item.clone()]);
        assert_eq!(
            seat_plan, plan,
            "seat and lead read the same saved projection"
        );
        drop(seat_plan);
        assert_host_read_is_project_scoped(&runtime, project, seat, &plan).await;

        let messages = provider.observed_messages.lock().unwrap().clone();
        assert_unfinished_plan_nudge(
            &messages,
            &active_item.title,
            &pending_item.title,
            "Save this todo item",
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn provider_follows_saved_todo_cursors_until_all_pages_are_read() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let items = (0..(SAVED_PLAN_ITEM_WINDOW * 2 + 3))
            .map(|index| TodoItem {
                id: TodoItemId::new(),
                title: format!("Saved step {index}"),
                status: if index == 0 {
                    TodoStatus::InProgress
                } else {
                    TodoStatus::Pending
                },
                blocked_reason: None,
            })
            .collect::<Vec<_>>();
        let expected_ids = items
            .iter()
            .map(|item| item.id.to_string())
            .collect::<Vec<_>>();
        let mut provider = todo_provider(
            items.clone(),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            None,
        );
        Arc::get_mut(&mut provider)
            .expect("the new provider has no other owners")
            .follow_read_pages = true;
        let (runtime, route) = todo_runtime(root.path(), provider.clone());
        create_todo_work(&runtime, project, seat, task).await;

        generate_todo_run(&runtime, route, project, seat, task, RunId::new())
            .await
            .unwrap();

        assert_eq!(provider.calls.load(Ordering::SeqCst), 4);
        assert_eq!(provider.read_page_calls.load(Ordering::SeqCst), 2);
        assert_eq!(*provider.observed_page_ids.lock().unwrap(), expected_ids);
        let plan = runtime
            .seat_todo_plan_for_user(
                &DecisionReadContext::for_local_user(vec![project]).unwrap(),
                project,
                seat,
            )
            .await
            .unwrap();
        assert_eq!(plan.items, items);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn saved_todo_plan_is_reinjected_after_prior_conversation_history_is_replaced() {
        let (_root, runtime, project, seat, task, provider, active_item, pending_item) =
            run_unfinished_plan_fixture().await;
        let original_plan = runtime
            .seat_todo_plan_for_user(
                &DecisionReadContext::for_local_user(vec![project]).unwrap(),
                project,
                seat,
            )
            .await
            .unwrap();
        assert_eq!(original_plan.revision, 1);
        assert_eq!(
            original_plan.items,
            vec![active_item.clone(), pending_item.clone()]
        );

        // A new generation starts from replacement history, standing in for history removed by
        // compaction. The durable plan must be rehydrated independently from Store.
        let fresh_user_message = "Continue after compacted history";
        generate_todo_run_with_message(
            &runtime,
            RouteId::from("todo-test-route"),
            project,
            seat,
            task,
            RunId::new(),
            fresh_user_message,
        )
        .await
        .unwrap();

        let requests = provider.observed_messages.lock().unwrap().clone();
        let fresh_request = requests.last().expect("fresh generation reaches provider");
        let user_messages = fresh_request
            .iter()
            .filter(|(role, _)| *role == Role::User)
            .collect::<Vec<_>>();
        assert_eq!(user_messages.len(), 1);
        assert_eq!(user_messages[0].1, vec![fresh_user_message.to_owned()]);
        assert!(
            !fresh_request.iter().any(|(_, blocks)| blocks
                .iter()
                .any(|text| text.contains("Save this todo item"))),
            "the previous conversation history was replaced"
        );
        assert_unfinished_plan_nudge(
            std::slice::from_ref(fresh_request),
            &active_item.title,
            &pending_item.title,
            fresh_user_message,
        );
        let nudge_text = fresh_request
            .iter()
            .filter(|(role, _)| *role == Role::System)
            .flat_map(|(_, blocks)| blocks)
            .find(|text| text.contains(&active_item.title))
            .expect("the saved plan is rehydrated as system context");
        assert!(nudge_text.contains("- active [id="));
        assert!(nudge_text.contains("- pending [id="));

        let retained_plan = runtime
            .seat_todo_plan_for_user(
                &DecisionReadContext::for_local_user(vec![project]).unwrap(),
                project,
                seat,
            )
            .await
            .unwrap();
        assert_eq!(retained_plan, original_plan);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn open_todo_nudge_includes_the_saved_blocker_reason() {
        let blocker = "Waiting for repository access";
        let (_root, runtime, project, seat, _task, provider, active_item, pending_item) =
            run_plan_fixture(false, Some(blocker.to_owned())).await;

        let messages = provider.observed_messages.lock().unwrap().clone();
        assert_unfinished_plan_nudge(
            &messages,
            &active_item.title,
            &pending_item.title,
            "Save this todo item",
        );
        let nudge = messages
            .iter()
            .flat_map(|request| request.iter())
            .find_map(|(role, blocks)| {
                (*role == Role::System)
                    .then(|| blocks.iter().find(|text| text.contains(&active_item.title)))
                    .flatten()
            })
            .expect("the saved-plan nudge is included in provider context");
        assert!(nudge.contains(blocker));
        let saved_plan = runtime
            .seat_todo_plan_for_user(
                &DecisionReadContext::for_local_user(vec![project]).unwrap(),
                project,
                seat,
            )
            .await
            .unwrap();
        assert_eq!(
            saved_plan.items[0].blocked_reason.as_deref(),
            Some(blocker),
            "the reason shown to the provider is the persisted plan reason"
        );

        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn held_human_control_prevents_an_open_todo_nudge_dispatch() {
        let (_root, runtime, project, seat, task, provider, _active_item, _pending_item) =
            run_unfinished_plan_fixture().await;
        let calls_before_hold = provider.calls.load(Ordering::SeqCst);
        let messages_before_hold = provider.observed_messages.lock().unwrap().clone();
        let holder = "todo-nudge-human-control".to_owned();
        let expiry =
            hull_core::Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(300));
        let owner = runtime
            .acquire_owner(project, seat, holder.clone(), expiry)
            .await
            .unwrap();
        runtime
            .set_human_control_lease(
                CommandId::new(),
                project,
                seat,
                0,
                Some(crate::HumanControlLease {
                    project,
                    seat,
                    generation: owner.fence.generation,
                    control_revision: 1,
                    expires_at: expiry,
                }),
            )
            .await
            .unwrap();
        runtime
            .release_owner(project, owner.fence, holder)
            .await
            .unwrap();

        let result = generate_todo_run(
            &runtime,
            RouteId::from("todo-test-route"),
            project,
            seat,
            task,
            RunId::new(),
        )
        .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Store(StoreError::HumanControlActive))
        ));
        assert_eq!(provider.calls.load(Ordering::SeqCst), calls_before_hold);
        assert_eq!(
            *provider.observed_messages.lock().unwrap(),
            messages_before_hold,
            "held control must prevent a follow-up request carrying the todo nudge"
        );

        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn nudged_plan_finishes_and_cli_transcript_shows_saved_progress() {
        let (root, runtime, project, seat, _task, provider, active_item, pending_item) =
            run_plan_fixture(true, None).await;
        assert_eq!(provider.calls.load(Ordering::SeqCst), 3);

        let requests = provider.observed_messages.lock().unwrap().clone();
        let nudge_count = |request: &[(Role, Vec<String>)]| {
            request
                .iter()
                .filter(|(role, blocks)| {
                    *role == Role::System
                        && blocks.iter().any(|text| {
                            text.contains(&active_item.title)
                                && text.contains(&pending_item.title)
                                && text.to_ascii_lowercase().contains("continue")
                                && text.to_ascii_lowercase().contains("blocker")
                        })
                })
                .count()
        };
        assert_eq!(
            nudge_count(&requests[0]),
            0,
            "the plan is created on the first call"
        );
        assert_eq!(nudge_count(&requests[1]), 1, "the open plan gets one nudge");
        assert_eq!(
            nudge_count(&requests[2]),
            1,
            "the earlier nudge stays in conversation history but is not added again after completion"
        );

        let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
        let plan = runtime
            .seat_todo_plan_for_user(&context, project, seat)
            .await
            .unwrap();
        assert_eq!(plan.revision, 2);
        assert!(
            plan.items
                .iter()
                .all(|item| item.status == TodoStatus::Completed)
        );

        let transcript = crate::cli::execute(
            &runtime,
            project,
            root.path(),
            &crate::cli::CliCommand::SeatTranscript {
                seat: seat.to_string(),
                cursor: None,
            },
        )
        .await
        .unwrap();
        let transcript = serde_json::to_string(&transcript).unwrap();
        assert!(transcript.contains(&active_item.title));
        assert!(transcript.contains(&pending_item.title));
        assert!(transcript.contains("completed"));
        assert!(transcript.contains("todo saved"));

        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn finished_todo_plan_does_not_receive_an_open_todos_nudge() {
        assert_terminal_plan_does_not_nudge(TodoStatus::Completed).await;
    }

    #[tokio::test]
    async fn cancelled_todo_plan_does_not_receive_an_open_todos_nudge() {
        assert_terminal_plan_does_not_nudge(TodoStatus::Cancelled).await;
    }

    #[tokio::test]
    async fn restarting_a_runtime_with_an_open_todo_plan_does_not_repeat_a_wake() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let item = TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Resume the saved step".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        };
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = todo_provider(vec![item.clone()], outcomes, messages, None);
        let (runtime, route) = todo_runtime(root.path(), provider.clone());
        create_todo_work(&runtime, project, seat, task).await;
        generate_todo_run(&runtime, route, project, seat, task, RunId::new())
            .await
            .unwrap();
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();

        let restarted_provider = todo_provider(
            Vec::new(),
            Arc::new(std::sync::Mutex::new(Vec::new())),
            Arc::new(std::sync::Mutex::new(Vec::new())),
            None,
        );
        let (restarted, _) = todo_runtime(root.path(), restarted_provider.clone());
        let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
        assert_eq!(
            restarted
                .seat_todo_plan_for_user(&context, project, seat)
                .await
                .unwrap()
                .items,
            vec![item]
        );
        restarted
            .shutdown(crate::ShutdownMode::Drain)
            .await
            .unwrap();
        assert_eq!(
            restarted_provider.calls.load(Ordering::SeqCst),
            0,
            "opening a saved plan must not initiate a repeated model wake"
        );
    }

    #[tokio::test]
    async fn cancellation_stops_open_todo_continuation_without_a_later_provider_call() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let started = Arc::new(tokio::sync::Notify::new());
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = todo_provider(
            vec![TodoItem {
                id: hull_core::TodoItemId::new(),
                title: "Keep working until cancelled".into(),
                status: TodoStatus::InProgress,
                blocked_reason: None,
            }],
            outcomes,
            messages.clone(),
            Some(started.clone()),
        );
        let (runtime, route) = todo_runtime(root.path(), provider.clone());
        create_todo_work(&runtime, project, seat, task).await;
        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                generate_todo_run(&runtime, route, project, seat, task, run).await
            })
        };
        started.notified().await;
        let calls_at_cancel = provider.calls.load(Ordering::SeqCst);
        let requests_at_cancel = messages.lock().unwrap().clone();
        assert_eq!(
            calls_at_cancel, 2,
            "the follow-up request is already in flight"
        );
        assert!(has_nudge_for_titles(
            &requests_at_cancel,
            &["Keep working until cancelled"]
        ));
        runtime
            .submit(RuntimeCommand::Cancel {
                command_id: CommandId::new(),
                run,
            })
            .await
            .unwrap();
        assert!(matches!(
            generation.await.unwrap(),
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ));
        assert_eq!(provider.calls.load(Ordering::SeqCst), calls_at_cancel);
        assert!(
            *messages.lock().unwrap() == requests_at_cancel,
            "cancellation must not dispatch a later provider request or nudge"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn open_todo_nudge_cannot_exceed_the_seat_turn_limit() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = todo_provider(
            vec![TodoItem {
                id: hull_core::TodoItemId::new(),
                title: "Continue only within budget".into(),
                status: TodoStatus::InProgress,
                blocked_reason: None,
            }],
            outcomes,
            messages.clone(),
            None,
        );
        let (runtime, route) = todo_runtime(root.path(), provider.clone());
        create_todo_work(&runtime, project, seat, task).await;
        runtime
            .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
            .await
            .unwrap();
        assert!(matches!(
            generate_todo_run(&runtime, route, project, seat, task, RunId::new()).await,
            Err(RuntimeError::ToolRoundLimit)
        ));
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        assert!(
            !has_nudge_for_titles(&messages.lock().unwrap(), &["Continue only within budget"]),
            "the nudge cannot trigger another model call beyond the configured turn limit"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
