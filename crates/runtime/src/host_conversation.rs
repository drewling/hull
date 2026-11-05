//! Host-scoped plain-text conversation admission and provider dispatch.
//!
//! Transport RunId/AttemptId values are ephemeral provider correlation only. This path never
//! creates project runs, events, transcripts, tools, or project authorization.

use crate::{ProviderEvent, ProviderRequest, Runtime, RuntimeError};
use futures_util::StreamExt;
use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProviderCallId, Role,
    SeatId, ToolSchema,
};
use hull_store::{
    HostConversationDraft, HostConversationTurn, HostConversationTurnRecovery,
    HostConversationTurnState, literal_project_name_match,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

#[path = "host_conversation/stream.rs"]
mod stream;
pub use stream::{HostConversationStreamEvent, HostConversationStreamUpdate};

const HOST_CHAT_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You can have a general conversation, but you cannot access projects, files, or seats from this conversation. Do not claim to have taken project actions.";
const HOST_DELEGATION_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You may chat normally and have one optional action: hull_delegate_project_lead. Interpret the current message in plain language. Call the action only when the user clearly asks Hull to send a specific task to the lead of an active project. Do not treat questions, hypotheticals, conditions, negations, retractions, or incidental project mentions as a request. If delegation intent is unclear, ask one short question and do not call the action. If intent is clear but one unique active project cannot be identified from its full name in the current message, ask one short question and do not call the action. Never infer the project from selection, earlier turns, or context. The action records a concise task title. Never claim a task was recorded unless the action succeeds. Hull will report the actual task and project after success.";
const HOST_DELEGATION_TOOL_NAME: &str = "hull_delegate_project_lead";
const NO_PROVIDER_FAILURE: &str =
    "No provider is configured. Connect a provider in Settings, then try again.";
const EMPTY_REPLY_FAILURE: &str = "The provider returned no reply. Try sending a new message.";
const HOST_DELEGATION_TARGET_FAILURE: &str = "Which active project do you mean? I created no work.";
const HOST_DELEGATION_TARGET_CHECK_FAILURE: &str =
    "Hull could not check active project availability. No work was created; please try again.";
const HOST_DELEGATION_UNCERTAIN_FAILURE: &str = "Hull could not confirm that the request was recorded. Check the project's work before retrying.";
const HOST_DELEGATION_ARGUMENT_FAILURE: &str = "Hull could not record this request because the provider returned an invalid task title. Please resend the request.";
const HOST_DELEGATION_TOOL_UNAVAILABLE_FAILURE: &str = "Hull could not record this request because the provider did not run the delegation action. No project work was submitted.";
const HOST_DELEGATION_ACTION_UNAVAILABLE_FAILURE: &str =
    "Delegation is unavailable on this provider. No project work was submitted.";
const HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE: &str =
    "Hull did not record project work. No work was submitted.";

enum HostProviderResponse {
    Text(String),
    Failure(&'static str),
    Delegate { title: String },
}

struct HostDelegationTarget {
    project: ProjectId,
    name: String,
    lead: SeatId,
}

struct StartedHostToolCall {
    index: u32,
    provider_call_id: ProviderCallId,
    name: String,
    argument_fragments: String,
    arguments: Option<Value>,
    not_requested: bool,
}

/// Result of a host-conversation submission. `admitted_new` is false for a durable replay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostConversationSubmission {
    pub turn: HostConversationTurn,
    pub admitted_new: bool,
}

impl Runtime {
    /// Loads the host draft without selecting a project.
    ///
    /// # Errors
    /// Returns an error during shutdown or if Store access or draft decoding fails.
    pub async fn host_conversation_draft(&self) -> Result<HostConversationDraft, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(|store| store.host_conversation_draft())
            .await
    }

    /// Saves a revisioned host draft without selecting a project.
    ///
    /// # Errors
    /// Returns an error during shutdown, for invalid drafts, or on Store failure.
    pub async fn save_host_conversation_draft(
        &self,
        revision: u64,
        text: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.save_host_conversation_draft(revision, &text))
            .await
    }

    /// Loads the host-only transcript without creating or selecting a project context.
    ///
    /// # Errors
    /// Returns an error during shutdown or if saved history cannot be read or decoded.
    pub async fn host_conversation_history(
        &self,
    ) -> Result<Vec<HostConversationTurn>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(|store| store.host_conversation_history())
            .await
    }

    /// Call once after opening the host Store. Turns whose provider outcome was interrupted by a
    /// prior process are marked uncertain and are never automatically redispatched.
    ///
    /// # Errors
    /// Returns an error during shutdown or if the recovery transaction fails.
    pub async fn recover_host_conversation_after_restart(&self) -> Result<usize, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(|store| store.recover_pending_host_conversation_turns())
            .await
    }

    /// Records a local send failure only if the command has not already been persisted.
    ///
    /// Call after the send future completes and the post-Store-idle command lookup returns
    /// `None`. Store performs this insert-or-existing check atomically with normal admission.
    /// This method never dispatches a provider request or mutates the saved draft.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or the Store transaction fails.
    pub async fn record_unadmitted_host_conversation_turn(
        &self,
        command_id: CommandId,
        user_text: String,
        failure: String,
    ) -> Result<HostConversationTurnRecovery, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.record_unadmitted_host_conversation_turn(command_id, &user_text, &failure)
        })
        .await
    }

    /// Persists a host-only turn before dispatch. Replayed commands never dispatch a second time.
    ///
    /// # Errors
    /// Returns an error for invalid or conflicting input, shutdown, registry access, or Store
    /// failure. An error or `Uncertain` result does not prove that the provider received the
    /// message; cancellation can win before dispatch, and failures can occur after dispatch.
    pub async fn send_host_conversation_message(
        &self,
        command_id: CommandId,
        text: String,
        cancellation: CancellationToken,
    ) -> Result<HostConversationSubmission, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let text_for_store = text.clone();
        let (turn, admitted_new) = self
            .store_call(move |store| {
                store.begin_host_conversation_turn(command_id, &text_for_store)
            })
            .await?;
        if !admitted_new {
            return Ok(HostConversationSubmission { turn, admitted_new });
        }

        let mut sequence = 0;
        let result = self
            .run_admitted_host_conversation_turn(command_id, text, cancellation, &mut sequence)
            .await;
        match result {
            Ok(turn) => {
                self.publish_host_conversation_update(
                    command_id,
                    &mut sequence,
                    HostConversationStreamUpdate::TurnSettled(turn.clone()),
                );
                Ok(HostConversationSubmission { turn, admitted_new })
            }
            Err(error) => {
                self.publish_host_conversation_update(
                    command_id,
                    &mut sequence,
                    HostConversationStreamUpdate::ReconcileRequired,
                );
                Err(error)
            }
        }
    }

    async fn run_admitted_host_conversation_turn(
        &self,
        command_id: CommandId,
        text: String,
        cancellation: CancellationToken,
        sequence: &mut u64,
    ) -> Result<HostConversationTurn, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let resolved = registry.host_settings.as_ref().and_then(|settings| {
            settings.default_route.as_ref().and_then(|route_id| {
                let route = registry.routes.get(route_id)?.clone();
                let provider = registry.providers.get(&route.provider)?.clone();
                Some((route, provider))
            })
        });
        let Some((route, provider)) = resolved else {
            let failure = NO_PROVIDER_FAILURE.to_owned();
            let failed = self
                .store_call(move |store| store.fail_host_conversation_turn(command_id, &failure))
                .await?;
            return Ok(failed);
        };
        if !route
            .available_capabilities
            .contains(crate::Capability::Streaming)
            || !provider
                .adapter
                .capabilities(&route)
                .contains(crate::Capability::Streaming)
            || !provider
                .adapter
                .capabilities(&route)
                .supports(&route.required_capabilities)
        {
            let failure = NO_PROVIDER_FAILURE.to_owned();
            let failed = self
                .store_call(move |store| store.fail_host_conversation_turn(command_id, &failure))
                .await?;
            return Ok(failed);
        }

        let supports_delegation = route
            .available_capabilities
            .contains(crate::Capability::ToolCalls)
            && provider
                .adapter
                .capabilities(&route)
                .contains(crate::Capability::ToolCalls);

        let history = self
            .store_call(|store| store.host_conversation_history())
            .await?;
        let messages = host_messages(history, command_id, text.clone(), supports_delegation);

        let tools = supports_delegation
            .then(host_delegation_tool_schema)
            .into_iter()
            .collect();
        let request = ProviderRequest::new(route, messages, tools, None);
        if cancellation.is_cancelled() {
            return mark_uncertain_and_load(self, command_id).await;
        }
        let Some(stream) = (tokio::select! {
            () = cancellation.cancelled() => None,
            result = provider.adapter.stream(request, cancellation.clone()) => result.ok(),
        }) else {
            return mark_uncertain_and_load(self, command_id).await;
        };
        let Some(response) = completed_host_response(
            stream,
            &cancellation,
            self,
            command_id,
            sequence,
            supports_delegation,
        )
        .await
        else {
            return mark_uncertain_and_load(self, command_id).await;
        };
        if cancellation.is_cancelled() {
            return mark_uncertain_and_load(self, command_id).await;
        }
        let answer = self
            .answer_to_host_response(command_id, text, response)
            .await;
        let turn = self
            .store_call(move |store| store.complete_host_conversation_turn(command_id, &answer))
            .await?;
        Ok(turn)
    }

    async fn answer_to_host_response(
        &self,
        command_id: CommandId,
        text: String,
        response: HostProviderResponse,
    ) -> String {
        match response {
            HostProviderResponse::Text(response) if !response.trim().is_empty() => {
                safe_host_text_response(&response)
            }
            HostProviderResponse::Text(_) => EMPTY_REPLY_FAILURE.to_owned(),
            HostProviderResponse::Failure(failure) => failure.to_owned(),
            HostProviderResponse::Delegate { title } => {
                let title = title.trim().to_owned();
                match self.resolve_host_delegation_target(&text).await {
                    Ok(Some(target)) => match self
                        .create_host_delegated_project_work(
                            command_id,
                            text,
                            target.project,
                            target.name.clone(),
                            target.lead,
                            title.clone(),
                        )
                        .await
                    {
                        Ok(_) => format!(
                            "Recorded task \"{title}\" for the lead of {}. Hull cannot return the lead's result to this chat yet.",
                            target.name,
                        ),
                        Err(_) => HOST_DELEGATION_UNCERTAIN_FAILURE.to_owned(),
                    },
                    Ok(None) => HOST_DELEGATION_TARGET_FAILURE.to_owned(),
                    Err(_) => HOST_DELEGATION_TARGET_CHECK_FAILURE.to_owned(),
                }
            }
        }
    }

    async fn resolve_host_delegation_target(
        &self,
        source_user_text: &str,
    ) -> Result<Option<HostDelegationTarget>, RuntimeError> {
        const PAGE_SIZE: usize = 500;
        let mut offset = 0;
        let mut target: Option<(ProjectId, String)> = None;
        loop {
            let page = self.list_projects(offset, PAGE_SIZE).await?;
            for project in page.projects {
                if project.archived_at.is_some()
                    || !literal_project_name_match(source_user_text, &project.name)
                {
                    continue;
                }
                if target.is_some() {
                    return Ok(None);
                }
                target = Some((project.id, project.name));
            }
            let Some(next_offset) = page.next_offset else {
                break;
            };
            offset = next_offset;
        }
        let Some((project, name)) = target else {
            return Ok(None);
        };
        let designation = self.project_lead_designation(project).await?;
        let Some(lead) = designation.seat else {
            return Ok(None);
        };
        Ok(Some(HostDelegationTarget {
            project,
            name,
            lead,
        }))
    }
}

fn host_messages(
    history: Vec<HostConversationTurn>,
    command_id: CommandId,
    text: String,
    supports_delegation: bool,
) -> Vec<Message> {
    let system_prompt = if supports_delegation {
        HOST_DELEGATION_SYSTEM_PROMPT
    } else {
        HOST_CHAT_SYSTEM_PROMPT
    };
    let mut messages = vec![text_message(Role::System, system_prompt.to_owned())];
    for prior in history {
        if prior.command_id == command_id {
            break;
        }
        if prior.state == HostConversationTurnState::Completed {
            messages.push(text_message(Role::User, prior.user_text));
            if let Some(answer) = prior.assistant_text {
                messages.push(text_message(Role::Assistant, answer));
            }
        }
    }
    messages.push(text_message(Role::User, text));
    messages
}

async fn completed_host_response(
    mut stream: crate::ProviderStream,
    cancellation: &CancellationToken,
    runtime: &Runtime,
    command_id: CommandId,
    sequence: &mut u64,
    supports_delegation: bool,
) -> Option<HostProviderResponse> {
    let mut response = String::new();
    let mut tool_call: Option<StartedHostToolCall> = None;
    while let Some(event) = tokio::select! {
        () = cancellation.cancelled() => None,
        event = stream.next() => event,
    } {
        match event {
            Ok(ProviderEvent::TextDelta(delta)) => {
                response.push_str(&delta);
            }
            Ok(ProviderEvent::ToolCallStarted {
                index,
                provider_call_id,
                name,
            }) => {
                if !supports_delegation {
                    return Some(HostProviderResponse::Failure(
                        HOST_DELEGATION_ACTION_UNAVAILABLE_FAILURE,
                    ));
                }
                if name.trim().is_empty() || tool_call.is_some() {
                    return None;
                }
                tool_call = Some(StartedHostToolCall {
                    index,
                    provider_call_id,
                    name,
                    argument_fragments: String::new(),
                    arguments: None,
                    not_requested: false,
                });
            }
            Ok(ProviderEvent::ToolCallNotRequested { index }) => {
                let Some(started) = tool_call.as_mut() else {
                    return Some(HostProviderResponse::Failure(
                        HOST_DELEGATION_ACTION_UNAVAILABLE_FAILURE,
                    ));
                };
                if started.index != index || started.not_requested || started.arguments.is_some() {
                    return None;
                }
                started.not_requested = true;
            }
            Ok(ProviderEvent::ToolCallArgumentsDelta { index, fragment }) => {
                let started = tool_call.as_mut()?;
                if started.index != index
                    || started.not_requested
                    || started.arguments.is_some()
                    || started
                        .argument_fragments
                        .len()
                        .saturating_add(fragment.len())
                        > 4096
                {
                    return None;
                }
                started.argument_fragments.push_str(&fragment);
            }
            Ok(ProviderEvent::ToolCallComplete {
                index,
                provider_call_id,
                name,
                arguments,
            }) => {
                let started = tool_call.as_mut()?;
                if started.index != index
                    || started.provider_call_id != provider_call_id
                    || started.name != name
                    || started.not_requested
                    || started.arguments.is_some()
                {
                    return None;
                }
                if !started.argument_fragments.is_empty() {
                    let fragment_arguments =
                        serde_json::from_str::<Value>(&started.argument_fragments).ok()?;
                    if fragment_arguments != arguments {
                        return None;
                    }
                }
                started.arguments = Some(arguments);
            }
            Ok(ProviderEvent::Completed) => {
                let completed = completed_host_provider_response(response, tool_call)?;
                if !supports_delegation {
                    publish_no_tool_text_response(runtime, command_id, sequence, &completed);
                }
                return Some(completed);
            }
            // Host conversation intentionally has no tool dispatch path.
            Ok(ProviderEvent::Usage(_) | ProviderEvent::RateLimitWindow(_)) => {}
            Ok(_) | Err(_) => return None,
        }
    }
    None
}

fn publish_no_tool_text_response(
    runtime: &Runtime,
    command_id: CommandId,
    sequence: &mut u64,
    response: &HostProviderResponse,
) {
    let HostProviderResponse::Text(text) = response else {
        return;
    };
    let safe_text = safe_host_text_response(text);
    if !safe_text.is_empty() {
        runtime.publish_host_conversation_update(
            command_id,
            sequence,
            HostConversationStreamUpdate::TextDelta(safe_text),
        );
    }
}

fn completed_host_provider_response(
    response: String,
    tool_call: Option<StartedHostToolCall>,
) -> Option<HostProviderResponse> {
    if !response.trim().is_empty() {
        return Some(HostProviderResponse::Text(response));
    }
    let Some(started) = tool_call else {
        return Some(HostProviderResponse::Text(response));
    };
    if started.not_requested {
        return Some(HostProviderResponse::Failure(
            HOST_DELEGATION_TOOL_UNAVAILABLE_FAILURE,
        ));
    }
    if started.name != HOST_DELEGATION_TOOL_NAME {
        return None;
    }
    let arguments = started.arguments?;
    let schema = host_delegation_tool_schema();
    if !crate::tool_schema::tool_arguments_match(&schema.schema, &arguments) {
        return Some(HostProviderResponse::Failure(
            HOST_DELEGATION_ARGUMENT_FAILURE,
        ));
    }
    let Some(title) = arguments.get("title").and_then(Value::as_str) else {
        return Some(HostProviderResponse::Failure(
            HOST_DELEGATION_ARGUMENT_FAILURE,
        ));
    };
    if title.trim().is_empty() {
        return Some(HostProviderResponse::Failure(
            HOST_DELEGATION_ARGUMENT_FAILURE,
        ));
    }
    Some(HostProviderResponse::Delegate {
        title: title.to_owned(),
    })
}

fn host_delegation_tool_schema() -> ToolSchema {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "description": "A concise title for the specific task the user clearly asked you to send to a project lead.",
                "minLength": 1,
                "maxLength": 180
            }
        },
        "required": ["title"],
        "additionalProperties": false
    });
    ToolSchema {
        name: HOST_DELEGATION_TOOL_NAME.to_owned(),
        version: 1,
        schema_hash: ContentHash::sha256(schema.to_string().as_bytes()),
        schema,
    }
}

fn host_text_claims_delegation(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    [
        "i delegated ",
        "i've delegated ",
        "i have delegated ",
        "we delegated ",
        "recorded this request",
        "submitted this request",
        "queued this task",
        "assigned this task",
        "sent this task to",
    ]
    .iter()
    .any(|claim| lowered.contains(claim))
}

fn safe_host_text_response(text: &str) -> String {
    let text = text.trim();
    if host_text_claims_delegation(text) {
        HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE.to_owned()
    } else {
        text.to_owned()
    }
}

async fn mark_uncertain_and_load(
    runtime: &Runtime,
    command_id: CommandId,
) -> Result<HostConversationTurn, RuntimeError> {
    runtime
        .store_call(move |store| {
            store.mark_host_conversation_turn_uncertain(command_id)?;
            store
                .host_conversation_history()?
                .into_iter()
                .find(|turn| turn.command_id == command_id)
                .ok_or(hull_store::StoreError::InvalidTransition)
        })
        .await
}

fn text_message(role: Role, text: String) -> Message {
    Message::new(MessageId::new(), role, vec![ContentBlock::Text { text }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Capability, HostProviderRouteSettings, Provider, ProviderError, ProviderFuture,
        ProviderRegistration, ProviderStream, Route, RouteCapabilities,
    };
    use futures_util::{StreamExt, stream};
    use hull_providers::{CapabilityAvailability, ProviderId, RouteId};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use tokio::sync::broadcast;

    struct FailingProvider(Arc<AtomicUsize>);

    struct StreamingProvider {
        calls: Arc<AtomicUsize>,
        wait_after_delta: bool,
        fail_after_delta: bool,
    }

    struct ScriptedToolProvider {
        calls: Arc<AtomicUsize>,
        tools: Arc<Mutex<Vec<ToolSchema>>>,
        events: Vec<ProviderEvent>,
    }

    fn configured_runtime(directory: &tempfile::TempDir, provider: Arc<dyn Provider>) -> Runtime {
        let route_id = RouteId::from("host-stream-test");
        let runtime = Runtime::new(
            hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            vec![Route::new(
                route_id.clone(),
                ProviderId::from("host-stream-provider"),
                "https://provider.invalid",
                "fixture-model",
                None,
                RouteCapabilities {
                    required: [Capability::Streaming].into_iter().collect(),
                    available: [Capability::Streaming].into_iter().collect(),
                },
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("host-stream-provider"),
                name: "Host stream fixture".into(),
                adapter: provider,
            }],
        )
        .unwrap();
        runtime
            .set_initial_host_provider_route_settings(HostProviderRouteSettings {
                default_route: Some(route_id),
                ..HostProviderRouteSettings::default()
            })
            .unwrap();
        runtime
    }

    fn tool_capable_runtime(directory: &tempfile::TempDir, provider: Arc<dyn Provider>) -> Runtime {
        let route_id = RouteId::from("host-delegation-test");
        let runtime = Runtime::new(
            hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            vec![Route::new(
                route_id.clone(),
                ProviderId::from("host-delegation-provider"),
                "https://provider.invalid",
                "fixture-model",
                None,
                RouteCapabilities {
                    required: [Capability::Streaming].into_iter().collect(),
                    available: [Capability::Streaming, Capability::ToolCalls]
                        .into_iter()
                        .collect(),
                },
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("host-delegation-provider"),
                name: "Host delegation fixture".into(),
                adapter: provider,
            }],
        )
        .unwrap();
        runtime
            .set_initial_host_provider_route_settings(HostProviderRouteSettings {
                default_route: Some(route_id),
                ..HostProviderRouteSettings::default()
            })
            .unwrap();
        runtime
    }

    #[tokio::test]
    async fn host_turn_read_waits_for_previously_tracked_store_workers() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(
            hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let workers = runtime.inner.store_workers.clone();
        let worker = tokio::spawn(async move {
            workers
                .track(move || {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok::<(), RuntimeError>(())
                })
                .await
        });
        started_rx.await.unwrap();

        let command_id = CommandId::new();
        let read = runtime.host_conversation_turn_after_store_idle(command_id);
        tokio::pin!(read);
        let early_read = tokio::select! {
            result = &mut read => Some(result),
            () = tokio::time::sleep(std::time::Duration::from_millis(20)) => None,
        };
        release_tx.send(()).unwrap();
        worker.await.unwrap().unwrap();
        assert!(
            early_read.is_none(),
            "read returned before Store worker drained"
        );
        assert!(read.await.unwrap().is_none());
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    impl Provider for StreamingProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let events = if self.fail_after_delta {
                vec![
                    Ok(ProviderEvent::TextDelta("partial".into())),
                    Err(ProviderError::Cancelled),
                ]
            } else if self.wait_after_delta {
                vec![Ok(ProviderEvent::TextDelta("partial".into()))]
            } else {
                vec![
                    Ok(ProviderEvent::TextDelta("Hello".into())),
                    Ok(ProviderEvent::TextDelta(" world".into())),
                    Ok(ProviderEvent::Completed),
                ]
            };
            let wait_after_delta = self.wait_after_delta;
            Box::pin(async move {
                let stream: ProviderStream = if wait_after_delta {
                    Box::pin(
                        stream::iter(events)
                            .chain(stream::pending::<Result<ProviderEvent, ProviderError>>()),
                    )
                } else {
                    Box::pin(stream::iter(events))
                };
                Ok(stream)
            })
        }
    }

    impl Provider for ScriptedToolProvider {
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
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.tools.lock().unwrap() = request.tools().to_vec();
            let events = self.events.clone().into_iter().map(Ok).collect::<Vec<_>>();
            Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
        }
    }

    fn delegate_tool_events(include_clarification: bool) -> Vec<ProviderEvent> {
        let arguments = serde_json::json!({ "title": "Review release readiness" });
        let mut events = Vec::new();
        if include_clarification {
            events.push(ProviderEvent::TextDelta(
                "Which project do you mean?".into(),
            ));
        }
        events.extend([
            ProviderEvent::ToolCallStarted {
                index: 0,
                provider_call_id: ProviderCallId::new("host-delegation-call").unwrap(),
                name: HOST_DELEGATION_TOOL_NAME.into(),
            },
            ProviderEvent::ToolCallArgumentsDelta {
                index: 0,
                fragment: arguments.to_string(),
            },
            ProviderEvent::ToolCallComplete {
                index: 0,
                provider_call_id: ProviderCallId::new("host-delegation-call").unwrap(),
                name: HOST_DELEGATION_TOOL_NAME.into(),
                arguments,
            },
            ProviderEvent::Completed,
        ]);
        events
    }

    fn host_delegation_fixture(
        directory: &tempfile::TempDir,
        events: Vec<ProviderEvent>,
    ) -> (Runtime, Arc<AtomicUsize>, Arc<Mutex<Vec<ToolSchema>>>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let tools = Arc::new(Mutex::new(Vec::new()));
        let provider = Arc::new(ScriptedToolProvider {
            calls: calls.clone(),
            tools: tools.clone(),
            events,
        });
        (tool_capable_runtime(directory, provider), calls, tools)
    }

    #[test]
    fn host_delegate_tool_schema_is_supported_and_rejects_extra_fields() {
        let schema = host_delegation_tool_schema();
        assert!(crate::tool_schema::supported_host_tool_schema(
            &schema.schema
        ));
        assert!(crate::tool_schema::tool_arguments_match(
            &schema.schema,
            &serde_json::json!({ "title": "Review release readiness" })
        ));
        assert!(!crate::tool_schema::tool_arguments_match(
            &schema.schema,
            &serde_json::json!({
                "title": "Review release readiness",
                "project": "Atlas Project"
            })
        ));
        assert!(!crate::tool_schema::tool_arguments_match(
            &schema.schema,
            &serde_json::json!({ "title": "" })
        ));
    }

    #[tokio::test]
    async fn host_delegation_registers_one_tool_and_records_user_attributed_work() {
        let directory = tempfile::tempdir().unwrap();
        let project = hull_core::ProjectId::new();
        let lead = hull_core::SeatId::new();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        store
            .create_project(CommandId::new(), project, "Atlas Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        drop(store);

        let (runtime, calls, registered_tools) =
            host_delegation_fixture(&directory, delegate_tool_events(false));
        let command_id = CommandId::new();
        let submission = runtime
            .send_host_conversation_message(
                command_id,
                "Could you have the Atlas Project lead review release readiness?".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(submission.turn.state, HostConversationTurnState::Completed);
        assert!(
            submission.turn.assistant_text.as_deref().unwrap().contains(
                "Recorded task \"Review release readiness\" for the lead of Atlas Project"
            )
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        {
            let tools = registered_tools.lock().unwrap();
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0].name, HOST_DELEGATION_TOOL_NAME);
            assert_eq!(tools[0].schema["properties"].as_object().unwrap().len(), 1);
        }

        let (snapshot, wakes) = runtime
            .store_call(move |store| {
                Ok((
                    store.work_snapshot(
                        project,
                        hull_core::TaskId::from_uuid(uuid::Uuid::new_v5(
                            &command_id.as_uuid(),
                            b"host-delegated-project-work",
                        )),
                        8,
                    )?,
                    store.pending_wakes(project)?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(snapshot.title, "Review release readiness");
        assert_eq!(snapshot.obligations[0].owner, lead);
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].target, lead);

        let artifact = snapshot.execution_input.unwrap().artifact;
        let bytes = std::fs::read(
            directory
                .path()
                .join("artifacts")
                .join(artifact.path.as_str()),
        )
        .unwrap();
        assert_eq!(
            hull_core::ContentHash::sha256(&bytes),
            artifact.content_hash
        );
        let input: crate::WorkExecutionInputV1 = serde_json::from_slice(&bytes).unwrap();
        let ContentBlock::Text { text } = &input.messages[0].content()[0] else {
            panic!("host-delegated execution input should preserve the user's request");
        };
        assert!(text.starts_with("Asked by Hull for Tayo:\n"));
        assert!(text.contains("Could you have the Atlas Project lead review release readiness?"));
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn host_clarification_settles_turn_and_suppresses_later_tool_output() {
        let directory = tempfile::tempdir().unwrap();
        let project = hull_core::ProjectId::new();
        let lead = hull_core::SeatId::new();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        store
            .create_project(CommandId::new(), project, "Atlas Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        drop(store);

        let (runtime, calls, _) = host_delegation_fixture(&directory, delegate_tool_events(true));
        let command_id = CommandId::new();
        let text = "Please delegate a release review to Atlas Project.";
        let submission = runtime
            .send_host_conversation_message(command_id, text.into(), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(submission.turn.state, HostConversationTurnState::Completed);
        assert_eq!(
            submission.turn.assistant_text.as_deref(),
            Some("Which project do you mean?")
        );

        let replay = runtime
            .send_host_conversation_message(command_id, text.into(), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(replay.turn, submission.turn);
        assert!(!replay.admitted_new);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            runtime
                .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
                .await
                .unwrap()
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn host_tool_call_without_source_bound_project_asks_and_creates_no_work() {
        let directory = tempfile::tempdir().unwrap();
        let project = hull_core::ProjectId::new();
        let lead = hull_core::SeatId::new();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        store
            .create_project(CommandId::new(), project, "Atlas Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        drop(store);

        let (runtime, _, _) = host_delegation_fixture(&directory, delegate_tool_events(false));
        let submission = runtime
            .send_host_conversation_message(
                CommandId::new(),
                "Could you ask the project lead to review release readiness?".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(submission.turn.state, HostConversationTurnState::Completed);
        assert_eq!(
            submission.turn.assistant_text.as_deref(),
            Some(HOST_DELEGATION_TARGET_FAILURE)
        );
        assert!(
            runtime
                .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
                .await
                .unwrap()
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn host_does_not_claim_delegation_when_provider_returns_text_only() {
        let directory = tempfile::tempdir().unwrap();
        let project = hull_core::ProjectId::new();
        let lead = hull_core::SeatId::new();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        store
            .create_project(CommandId::new(), project, "Atlas Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        drop(store);

        let events = vec![
            ProviderEvent::TextDelta("Done, I delegated the review.".into()),
            ProviderEvent::Completed,
        ];
        let (runtime, _, _) = host_delegation_fixture(&directory, events);
        let mut stream_events = runtime.subscribe_host_conversation();
        let submission = runtime
            .send_host_conversation_message(
                CommandId::new(),
                "Please delegate a release review to Atlas Project.".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(submission.turn.state, HostConversationTurnState::Completed);
        assert_eq!(
            submission.turn.assistant_text.as_deref(),
            Some(HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE)
        );
        assert_eq!(
            stream_events.recv().await.unwrap().update,
            HostConversationStreamUpdate::TurnSettled(submission.turn.clone())
        );
        assert!(matches!(
            stream_events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert!(
            runtime
                .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
                .await
                .unwrap()
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn no_tool_route_sanitizes_false_delegation_claim_before_streaming() {
        let directory = tempfile::tempdir().unwrap();
        let project = hull_core::ProjectId::new();
        let lead = hull_core::SeatId::new();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        store
            .create_project(CommandId::new(), project, "Atlas Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        drop(store);

        let calls = Arc::new(AtomicUsize::new(0));
        let tools = Arc::new(Mutex::new(Vec::new()));
        let runtime = configured_runtime(
            &directory,
            Arc::new(ScriptedToolProvider {
                calls,
                tools: tools.clone(),
                events: vec![
                    ProviderEvent::TextDelta("Done, I dele".into()),
                    ProviderEvent::TextDelta("gated the review.".into()),
                    ProviderEvent::Completed,
                ],
            }),
        );
        let mut stream_events = runtime.subscribe_host_conversation();
        let submission = runtime
            .send_host_conversation_message(
                CommandId::new(),
                "Please delegate a release review to Atlas Project.".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(submission.turn.state, HostConversationTurnState::Completed);
        assert_eq!(
            submission.turn.assistant_text.as_deref(),
            Some(HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE)
        );
        assert!(tools.lock().unwrap().is_empty());
        assert_eq!(
            stream_events.recv().await.unwrap().update,
            HostConversationStreamUpdate::TextDelta(HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE.into())
        );
        assert_eq!(
            stream_events.recv().await.unwrap().update,
            HostConversationStreamUpdate::TurnSettled(submission.turn.clone())
        );
        assert!(matches!(
            stream_events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert!(
            runtime
                .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
                .await
                .unwrap()
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn unconfigured_host_chat_retains_input_without_requiring_a_project() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(
            hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime
            .save_host_conversation_draft(1, "Keep my draft".into())
            .await
            .unwrap();
        let command = CommandId::new();
        let submission = runtime
            .send_host_conversation_message(
                command,
                "Keep my draft".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(submission.turn.state, HostConversationTurnState::Failed);
        assert_eq!(
            submission.turn.failure.as_deref(),
            Some(NO_PROVIDER_FAILURE)
        );
        assert_eq!(
            runtime.host_conversation_history().await.unwrap(),
            vec![submission.turn]
        );
        assert_eq!(
            runtime.host_conversation_draft().await.unwrap().text,
            "Keep my draft"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    impl Provider for FailingProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(ProviderError::Transient) })
        }
    }

    #[tokio::test]
    async fn ambiguous_host_provider_failure_is_uncertain_and_not_replayed() {
        let directory = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let route_id = RouteId::from("host-failure-test");
        let route = Route::new(
            route_id.clone(),
            ProviderId::from("fixture"),
            "https://provider.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
        );
        let runtime = Runtime::new(
            hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: ProviderId::from("fixture"),
                name: "Fixture provider".into(),
                adapter: Arc::new(FailingProvider(calls.clone())),
            }],
        )
        .unwrap();
        runtime
            .set_initial_host_provider_route_settings(HostProviderRouteSettings {
                default_route: Some(route_id),
                ..HostProviderRouteSettings::default()
            })
            .unwrap();

        let command_id = CommandId::new();
        let first = runtime
            .send_host_conversation_message(
                command_id,
                "Keep this message".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(first.turn.state, HostConversationTurnState::Uncertain);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let replay = runtime
            .send_host_conversation_message(
                command_id,
                "Keep this message".into(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(!replay.admitted_new);
        assert_eq!(replay.turn.state, HostConversationTurnState::Uncertain);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn host_conversation_stream_orders_deltas_and_replay_emits_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = configured_runtime(
            &directory,
            Arc::new(StreamingProvider {
                calls: calls.clone(),
                wait_after_delta: false,
                fail_after_delta: false,
            }),
        );
        let command_id = CommandId::new();
        let mut events = runtime.subscribe_host_conversation();

        let submitted = runtime
            .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
            .await
            .unwrap();
        assert!(submitted.admitted_new);
        assert_eq!(
            submitted.turn.assistant_text.as_deref(),
            Some("Hello world")
        );

        let text = events.recv().await.unwrap();
        let terminal = events.recv().await.unwrap();
        assert_eq!([text.sequence, terminal.sequence], [1, 2]);
        assert_eq!([text.command_id, terminal.command_id], [command_id; 2]);
        assert_eq!(
            text.update,
            HostConversationStreamUpdate::TextDelta("Hello world".into())
        );
        assert_eq!(
            terminal.update,
            HostConversationStreamUpdate::TurnSettled(submitted.turn.clone())
        );
        assert_eq!(
            runtime.host_conversation_history().await.unwrap(),
            vec![submitted.turn.clone()],
            "the durable turn is authoritative"
        );

        let replay = runtime
            .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
            .await
            .unwrap();
        assert!(!replay.admitted_new);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cancelling_host_stream_settles_with_durable_uncertainty() {
        let directory = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = configured_runtime(
            &directory,
            Arc::new(StreamingProvider {
                calls: calls.clone(),
                wait_after_delta: true,
                fail_after_delta: false,
            }),
        );
        let command_id = CommandId::new();
        let mut events = runtime.subscribe_host_conversation();
        let cancellation = CancellationToken::new();
        let send = {
            let runtime = runtime.clone();
            let cancellation = cancellation.clone();
            tokio::spawn(async move {
                runtime
                    .send_host_conversation_message(command_id, "hello".into(), cancellation)
                    .await
            })
        };

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        cancellation.cancel();

        let submitted = send.await.unwrap().unwrap();
        assert_eq!(submitted.turn.state, HostConversationTurnState::Uncertain);
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(terminal.command_id, command_id);
        assert_eq!(terminal.sequence, 1);
        assert_eq!(
            terminal.update,
            HostConversationStreamUpdate::TurnSettled(submitted.turn.clone())
        );
        assert_eq!(
            runtime.host_conversation_history().await.unwrap(),
            vec![submitted.turn]
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn pre_dispatch_cancellation_is_uncertain_without_claiming_provider_receipt() {
        let directory = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = configured_runtime(
            &directory,
            Arc::new(StreamingProvider {
                calls: calls.clone(),
                wait_after_delta: false,
                fail_after_delta: false,
            }),
        );
        let command_id = CommandId::new();
        let mut events = runtime.subscribe_host_conversation();
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let submitted = runtime
            .send_host_conversation_message(command_id, "hello".into(), cancellation)
            .await
            .unwrap();

        assert_eq!(submitted.turn.state, HostConversationTurnState::Uncertain);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(matches!(
            events.recv().await.unwrap().update,
            HostConversationStreamUpdate::TurnSettled(HostConversationTurn {
                state: HostConversationTurnState::Uncertain,
                ..
            })
        ));
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn failed_host_stream_does_not_publish_unfinished_text() {
        let directory = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = configured_runtime(
            &directory,
            Arc::new(StreamingProvider {
                calls: calls.clone(),
                wait_after_delta: false,
                fail_after_delta: true,
            }),
        );
        let command_id = CommandId::new();
        let mut events = runtime.subscribe_host_conversation();

        let submitted = runtime
            .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
            .await
            .unwrap();

        let terminal = events.recv().await.unwrap();
        assert_eq!(terminal.command_id, command_id);
        assert_eq!(terminal.sequence, 1);
        assert_eq!(submitted.turn.state, HostConversationTurnState::Uncertain);
        assert_eq!(
            terminal.update,
            HostConversationStreamUpdate::TurnSettled(submitted.turn)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn lagged_host_stream_reconciles_the_lost_terminal_from_history() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = configured_runtime(
            &directory,
            Arc::new(StreamingProvider {
                calls: Arc::new(AtomicUsize::new(0)),
                wait_after_delta: false,
                fail_after_delta: false,
            }),
        );
        let command_id = CommandId::new();
        let mut events = runtime.subscribe_host_conversation();
        let submitted = runtime
            .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
            .await
            .unwrap();
        for _ in 0..2 {
            events.recv().await.unwrap();
        }

        let mut sequence = 0;
        runtime.publish_host_conversation_update(
            command_id,
            &mut sequence,
            HostConversationStreamUpdate::TurnSettled(submitted.turn.clone()),
        );
        for _ in 0..crate::PROVISIONAL_CAPACITY {
            runtime.publish_host_conversation_update(
                CommandId::new(),
                &mut sequence,
                HostConversationStreamUpdate::TextDelta("later update".into()),
            );
        }

        assert!(matches!(
            events.recv().await,
            Err(broadcast::error::RecvError::Lagged(missed)) if missed > 0
        ));
        assert_eq!(
            runtime.host_conversation_history().await.unwrap(),
            vec![submitted.turn],
            "a lagged stream recovers from durable history, even when its terminal was overwritten"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
