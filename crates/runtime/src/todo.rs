use hull_core::{
    Actor, CommandId, ContentBlock, ContentHash, OwnerFence, TodoItem, TodoPlanContent, ToolCall,
    ToolOutcome, ToolSchema,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::{
    DecisionReadContext, Runtime, RuntimeError,
    tools::{RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration},
};

const TOOL_NAME: &str = "todo";

impl Runtime {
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoArguments {
    action: String,
    expected_revision: Option<u64>,
    items: Option<Vec<TodoItem>>,
}

struct TodoTool {
    store: Arc<Mutex<Option<Store>>>,
    schema: ToolSchema,
}

pub(super) fn tool_registration(
    store: Arc<Mutex<Option<Store>>>,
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
                        "id": {"type": "string"},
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
        let store = self.store.lock().ok().and_then(|store| store.clone());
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
                return Ok(tool_error(
                    "invalid_arguments",
                    "Todo arguments are invalid.",
                ));
            };
            let project = context.run.scope.project();
            let seat = context.run.owner.seat;
            let actor = Actor::Seat(seat);
            let result = match arguments.action.as_str() {
                "read" => tokio::task::spawn_blocking(move || {
                    store.get_seat_todo_plan(actor, &[], project, seat)
                })
                .await
                .map_err(|_| ToolFailure)?,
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
                        run: context.run.run,
                        actor,
                        fence: OwnerFence::new(seat, context.run.owner.generation),
                        expected_revision,
                        content: TodoPlanContent { items },
                    };
                    tokio::task::spawn_blocking(move || {
                        store
                            .replace_seat_todo_plan(input)
                            .map(|commit| commit.plan)
                    })
                    .await
                    .map_err(|_| ToolFailure)?
                }
                _ => {
                    return Ok(tool_error(
                        "invalid_action",
                        "Todo action is not supported.",
                    ));
                }
            };
            match result {
                Ok(plan) => match serde_json::to_string(&plan) {
                    Ok(text) => Ok(ToolOutcome::Success {
                        content: vec![ContentBlock::Text { text }],
                    }),
                    Err(_) => Err(ToolFailure),
                },
                Err(error) => Ok(store_error(&error)),
            }
        })
    }
}

fn tool_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn store_error(error: &StoreError) -> ToolOutcome {
    match error {
        StoreError::RevisionConflict => tool_error(
            "revision_conflict",
            "The todo plan changed. Read it again before replacing it.",
        ),
        StoreError::InvalidTodoPlan => {
            tool_error("invalid_todo_plan", "The resulting todo plan is invalid.")
        }
        StoreError::TodoNotAuthorized => {
            tool_error("not_authorized", "This seat cannot update that todo plan.")
        }
        _ => tool_error("todo_store_failed", "The todo plan could not be saved."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProviderRegistration, Runtime, RuntimeCommand};
    use futures_util::stream;
    use hull_core::{
        AttemptId, ContentBlock, Message, MessageId, ProjectId, ProjectRelativePath, Role, RunId,
        Scope, SeatId, SourceRevision, TaskId, TodoStatus,
    };
    use hull_providers::{
        Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
        ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
    };
    use std::{
        collections::BTreeSet,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct TodoToolProvider {
        calls: AtomicUsize,
        observed_outcomes: Arc<std::sync::Mutex<Vec<ToolOutcome>>>,
        observed_messages: Arc<std::sync::Mutex<Vec<Vec<(Role, Vec<String>)>>>>,
        items: Vec<TodoItem>,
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
            _cancellation: CancellationToken,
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
                Box::pin(async move {
                    let provider_call_id = hull_core::ProviderCallId::new("todo-call").unwrap();
                    let arguments = json!({
                        "action": "replace",
                        "expected_revision": 0,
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
                    Ok(Box::pin(stream::iter(events)) as ProviderStream)
                })
            } else {
                let observed_outcomes = self.observed_outcomes.clone();
                Box::pin(async move {
                    let outcomes = request
                        .messages()
                        .iter()
                        .flat_map(hull_core::Message::content)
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
        let unrelated = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
        assert!(matches!(
            runtime
                .seat_todo_plan_for_user(&unrelated, project, seat)
                .await,
            Err(RuntimeError::Store(StoreError::TodoNotAuthorized))
        ));
    }

    #[tokio::test]
    async fn unfinished_todo_plan_is_nudged_as_harness_context_before_generation_finishes() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let active_item = TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Persist the active step".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        };
        let remaining_item = TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Verify the remaining step".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        };
        let observed_outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_messages = Arc::new(std::sync::Mutex::new(Vec::new()));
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
        let provider = Arc::new(TodoToolProvider {
            calls: AtomicUsize::new(0),
            observed_outcomes: observed_outcomes.clone(),
            observed_messages: observed_messages.clone(),
            items: vec![active_item.clone(), remaining_item.clone()],
        });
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
        let scope = Scope::new(project, None, None).unwrap();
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
                scope,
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

        assert!(provider.calls.load(Ordering::SeqCst) >= 2);
        assert!(
            observed_outcomes
                .lock()
                .unwrap()
                .iter()
                .any(|outcome| { matches!(outcome, ToolOutcome::Success { .. }) }),
            "the provider should receive the successful persisted todo result: {:?}",
            observed_outcomes.lock().unwrap().as_slice()
        );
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
        assert_eq!(
            plan.items,
            vec![active_item.clone(), remaining_item.clone()]
        );
        assert_host_read_is_project_scoped(&runtime, project, seat, &plan).await;

        let messages = observed_messages.lock().unwrap();
        let nudge_requests = messages
            .iter()
            .filter(|request_messages| {
                request_messages.iter().any(|(role, blocks)| {
                    *role == Role::System
                        && blocks.iter().any(|text| {
                            text.contains(&active_item.title)
                                && text.contains(&remaining_item.title)
                                && text.to_ascii_lowercase().contains("continue")
                                && text.to_ascii_lowercase().contains("blocker")
                        })
                })
            })
            .count();
        assert_eq!(
            nudge_requests, 1,
            "unfinished saved work needs one harness nudge"
        );
        let nudged_request = messages
            .iter()
            .find(|request_messages| {
                request_messages.iter().any(|(role, blocks)| {
                    *role == Role::System
                        && blocks.iter().any(|text| {
                            text.contains(&active_item.title)
                                && text.contains(&remaining_item.title)
                        })
                })
            })
            .expect("the unfinished plan nudge is present");
        assert_eq!(
            nudged_request
                .iter()
                .filter(|(role, _)| *role == Role::User)
                .count(),
            1,
            "the harness nudge must not be injected as a user message"
        );
        assert!(
            nudged_request
                .iter()
                .filter(|(role, _)| *role == Role::User)
                .flat_map(|(_, blocks)| blocks)
                .any(|text| text == "Save this todo item"),
            "the original user message remains the only user message"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
