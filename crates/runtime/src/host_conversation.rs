//! Host-scoped plain-text conversation admission and provider dispatch.
//!
//! Transport RunId/AttemptId values are ephemeral provider correlation only. This path never
//! creates project runs, events, transcripts, tools, or project authorization.

use crate::{ProviderEvent, ProviderRequest, Runtime, RuntimeError};
use futures_util::StreamExt;
use hull_core::{
    CommandId, ContentBlock, ContentHash, DomainEvent, EventCursor, Message, MessageId, ProjectId,
    ProviderCallId, Role, RunState, SeatId, TaskId, ToolSchema,
};
use hull_store::{
    HostConversationDraft, HostConversationTurn, HostConversationTurnRecovery,
    HostConversationTurnState, ProjectListItem,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

#[path = "host_conversation/stream.rs"]
mod stream;
pub use stream::{HostConversationStreamEvent, HostConversationStreamUpdate};

const HOST_CHAT_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You can have a general conversation, but you cannot access projects, files, or seats from this conversation. Do not claim to have taken project actions.";
const HOST_DELEGATION_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You may chat normally and have one optional action: hull_delegate_project_lead. Interpret the current message in plain language. Call the action only when the user clearly asks Hull to send a specific task to the lead of an active project. Do not treat questions about whether or how to delegate, hypotheticals, conditions, negations, retractions, or incidental project mentions as a request. If delegation intent is unclear, ask one short question and do not call the action. Use the active project names provided below. If the user names a project, pass its name in the project argument. If no project is named, omit project only when the complete list contains exactly one active project. The action records a concise task title. Never claim a task was recorded unless the action succeeds. Hull will report the actual task and project after success.";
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
const HOST_DELEGATION_RESULT_UNAVAILABLE: &str = "The lead's work was recorded, but Hull could not load the final reply from the project transcript.";
const HOST_DELEGATION_NO_FINAL_REPLY: &str =
    "The lead's run ended without a final text reply. Check the project work for details.";

enum HostProviderResponse {
    Text(String),
    Failure(&'static str),
    Delegate {
        project: Option<String>,
        title: String,
    },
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
        let active_projects = if supports_delegation {
            self.all_active_projects().await?
        } else {
            Vec::new()
        };
        let messages = host_messages(
            history,
            command_id,
            text.clone(),
            supports_delegation,
            &active_projects,
        );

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
        let answer = tokio::select! {
            () = cancellation.cancelled() => return mark_uncertain_and_load(self, command_id).await,
            answer = self.answer_to_host_response(command_id, text, response, active_projects) => answer,
        };
        let turn = self
            .store_call(move |store| store.complete_host_conversation_turn(command_id, &answer))
            .await?;
        Ok(turn)
    }

    async fn all_active_projects(&self) -> Result<Vec<ProjectListItem>, RuntimeError> {
        let mut projects = Vec::new();
        let mut offset = 0;
        loop {
            let page = self.list_projects(offset, 500).await?;
            projects.extend(
                page.projects
                    .into_iter()
                    .filter(|project| project.archived_at.is_none()),
            );
            let Some(next_offset) = page.next_offset else {
                return Ok(projects);
            };
            offset = next_offset;
        }
    }

    async fn answer_to_host_response(
        &self,
        command_id: CommandId,
        text: String,
        response: HostProviderResponse,
        active_projects: Vec<ProjectListItem>,
    ) -> String {
        match response {
            HostProviderResponse::Text(response) if !response.trim().is_empty() => {
                safe_host_text_response(&response)
            }
            HostProviderResponse::Text(_) => EMPTY_REPLY_FAILURE.to_owned(),
            HostProviderResponse::Failure(failure) => failure.to_owned(),
            HostProviderResponse::Delegate {
                project: requested_project,
                title,
            } => {
                let title = title.trim().to_owned();
                match self
                    .resolve_host_delegation_target(requested_project.as_deref(), active_projects)
                    .await
                {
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
                        Ok((task, cursor)) => self
                            .wait_for_host_delegated_result(
                                target.project,
                                target.lead,
                                task,
                                cursor,
                            )
                            .await
                            .map_or_else(
                                |_| HOST_DELEGATION_RESULT_UNAVAILABLE.to_owned(),
                                |reply| {
                                    reply.map_or_else(
                                        || HOST_DELEGATION_NO_FINAL_REPLY.to_owned(),
                                        |text| {
                                            format!(
                                                "The lead of {} completed the task:\n\n{text}",
                                                target.name,
                                            )
                                        },
                                    )
                                },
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
        requested_name: Option<&str>,
        projects: Vec<ProjectListItem>,
    ) -> Result<Option<HostDelegationTarget>, RuntimeError> {
        let target = match requested_name {
            Some(name) => {
                let mut matches = projects
                    .into_iter()
                    .filter(|project| project.archived_at.is_none())
                    .filter(|project| project.name.eq_ignore_ascii_case(name.trim()))
                    .collect::<Vec<_>>();
                (matches.len() == 1).then(|| matches.pop()).flatten()
            }
            None if projects.len() == 1 => projects.into_iter().next(),
            None => None,
        };
        let Some(target) = target else {
            return Ok(None);
        };
        let project = target.id;
        let name = target.name;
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

    async fn wait_for_host_delegated_result(
        &self,
        project: ProjectId,
        lead: SeatId,
        task: TaskId,
        cursor: EventCursor,
    ) -> Result<Option<String>, RuntimeError> {
        let mut events = self.subscribe_project_events(project, cursor)?;
        loop {
            let page = events.next_page().await?;
            let terminal_runs = page
                .events
                .iter()
                .filter_map(|event| match &event.event {
                    DomainEvent::RunTransitioned { run, state } if *state != RunState::Running => {
                        Some((*run, *state))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();

            if !terminal_runs.is_empty() {
                let delegated_run = self
                    .store_call(move |store| store.latest_run_for_task(project, task))
                    .await?;
                if let Some(record) = delegated_run.filter(|record| record.context.owner == lead)
                    && let Some((run, state)) = terminal_runs
                        .into_iter()
                        .find(|(run, state)| *run == record.context.run && *state == record.state)
                {
                    if state != RunState::Completed {
                        return Ok(None);
                    }
                    return self.final_assistant_text(project, run).await;
                }
            }

            let _ = events.acknowledge(page.next_cursor);
        }
    }
}

fn host_messages(
    history: Vec<HostConversationTurn>,
    command_id: CommandId,
    text: String,
    supports_delegation: bool,
    active_projects: &[ProjectListItem],
) -> Vec<Message> {
    let system_prompt = if supports_delegation {
        format!(
            "{HOST_DELEGATION_SYSTEM_PROMPT}\n\nActive projects:\n{}",
            active_projects
                .iter()
                .map(|project| project.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        )
    } else {
        HOST_CHAT_SYSTEM_PROMPT.to_owned()
    };
    let mut messages = vec![text_message(Role::System, system_prompt)];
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
    let project = arguments
        .get("project")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if title.trim().is_empty() {
        return Some(HostProviderResponse::Failure(
            HOST_DELEGATION_ARGUMENT_FAILURE,
        ));
    }
    Some(HostProviderResponse::Delegate {
        project,
        title: title.to_owned(),
    })
}

fn host_delegation_tool_schema() -> ToolSchema {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "project": {
                "type": "string",
                "description": "The name of an active project, when the user specified one.",
                "minLength": 1,
                "maxLength": 180
            },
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
#[path = "host_conversation/tests.rs"]
mod tests;
