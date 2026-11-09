//! Host-scoped plain-text conversation admission and provider dispatch.
//!
//! Transport RunId/AttemptId values are ephemeral provider correlation only. Project reads use
//! existing Runtime APIs, while writes use the Store-validated host delegation path.

use crate::{
    ProjectSeatCursor, ProviderEvent, ProviderRequest, Runtime, RuntimeError, ToolRegistration,
};
use futures_util::StreamExt;
use hull_core::{
    CommandId, ContentBlock, ContentHash, DomainEvent, EventCursor, Message, MessageId, ProjectId,
    ProviderCallId, Role, RunState, SeatId, TaskId, ToolSchema,
};
use hull_store::{
    HostConversationDraft, HostConversationTurn, HostConversationTurnRecovery,
    HostConversationTurnState, ProjectListItem, literal_project_name_match,
};
use serde_json::Value;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

#[path = "host_conversation/stream.rs"]
mod stream;
pub use stream::{HostConversationStreamEvent, HostConversationStreamUpdate};

const HOST_CHAT_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You can have a general conversation, but you cannot access projects, files, or seats from this conversation. Do not claim to have taken project actions.";
const HOST_PROJECT_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You may chat normally and use these actions for the current message: hull_list_active_projects, project.list_seats, project.list_active_work, and hull_delegate_project_lead. Use hull_list_active_projects to discover active projects. Project read arguments must identify a project named in the user's current message by its unique first-word short name or exact full name. If the short name is ambiguous, ask one short question and include the full names. Never infer a project for a read from selection, earlier turns, or context. Use the read actions to answer questions about seats or active work rather than guessing. Call hull_delegate_project_lead only when the user clearly asks Hull to send a specific task to the lead of an active project. Pass a named project when the user names one. If no project is named, omit the project only when the complete active-project list below contains exactly one project. Do not treat questions about whether or how to delegate, hypotheticals, conditions, negations, retractions, or incidental project mentions as a request. If intent is unclear or multiple projects could be the target, ask one short question and do not call the action. The action records a concise task title. Never claim a task was recorded unless the action succeeds. Hull will report the actual task and project after success.";
const HOST_DELEGATION_TOOL_NAME: &str = "hull_delegate_project_lead";
const HOST_PROJECT_LIST_TOOL_NAME: &str = "hull_list_active_projects";
const HOST_PROJECT_SEATS_TOOL_NAME: &str = "project.list_seats";
const HOST_PROJECT_ACTIVE_WORK_TOOL_NAME: &str = "project.list_active_work";
const HOST_PROJECT_PAGE_SIZE: usize = 500;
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
const HOST_PROJECT_TARGET_FAILURE: &str =
    "Which active project do you mean? Use a unique short name or the full project name.";
const HOST_PROJECT_READ_FAILURE: &str =
    "Hull could not read that project's information. Please try again.";
const HOST_PROJECT_LIST_FAILURE: &str = "Hull could not list active projects. Please try again.";
const HOST_PROJECT_ARGUMENT_FAILURE: &str = "Hull could not use the project action because the provider returned invalid arguments. Please retry.";

enum HostProviderResponse {
    Text(String),
    Failure(&'static str),
    ListProjects,
    ListSeats {
        project: String,
        cursor: Option<ProjectSeatCursor>,
    },
    ActiveWork {
        project: String,
    },
    Delegate {
        project: Option<String>,
        title: String,
    },
}

struct HostProjectTarget {
    project: ProjectId,
    name: String,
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
    pub async fn recover_host_conversation_after_restart(&self) -> Result<(), RuntimeError> {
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
    ) -> Result<HostConversationTurn, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let text_for_store = text.clone();
        let (turn, admitted_new) = self
            .store_call(move |store| {
                store.begin_host_conversation_turn(command_id, &text_for_store)
            })
            .await?;
        if !admitted_new {
            return Ok(turn);
        }

        let result = self
            .run_admitted_host_conversation_turn(command_id, text, cancellation)
            .await;
        match result {
            Ok(turn) => {
                self.publish_host_conversation_update(
                    command_id,
                    HostConversationStreamUpdate::TurnSettled(turn.clone()),
                );
                Ok(turn)
            }
            Err(error) => {
                self.publish_host_conversation_update(
                    command_id,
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
        let adapter_capabilities = provider.adapter.capabilities(&route);
        if !route
            .available_capabilities
            .contains(crate::Capability::Streaming)
            || !adapter_capabilities.contains(crate::Capability::Streaming)
            || !adapter_capabilities.supports(&route.required_capabilities)
        {
            let failure = NO_PROVIDER_FAILURE.to_owned();
            let failed = self
                .store_call(move |store| store.fail_host_conversation_turn(command_id, &failure))
                .await?;
            return Ok(failed);
        }

        let supports_host_tools = route
            .available_capabilities
            .contains(crate::Capability::ToolCalls)
            && adapter_capabilities.contains(crate::Capability::ToolCalls);

        let history = self
            .store_call(|store| store.host_conversation_history())
            .await?;
        let active_projects = if supports_host_tools {
            self.active_projects_for_host_chat().await?
        } else {
            Vec::new()
        };
        let messages = host_messages(
            history,
            command_id,
            text.clone(),
            supports_host_tools,
            &active_projects,
        );

        let tools = if supports_host_tools {
            host_project_tool_schemas()
        } else {
            Vec::new()
        };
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
        let Some(response) =
            completed_host_response(stream, &cancellation, self, command_id, supports_host_tools)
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

    async fn active_projects_for_host_chat(&self) -> Result<Vec<ProjectListItem>, RuntimeError> {
        let mut offset = 0;
        let mut projects = Vec::new();
        loop {
            let page = self.list_projects(offset, HOST_PROJECT_PAGE_SIZE).await?;
            projects.extend(
                page.projects
                    .into_iter()
                    .filter(|project| project.archived_at.is_none()),
            );
            let Some(next_offset) = page.next_offset else {
                break;
            };
            offset = next_offset;
        }
        Ok(projects)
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
            HostProviderResponse::ListProjects => self
                .list_active_host_projects()
                .await
                .unwrap_or_else(|_| HOST_PROJECT_LIST_FAILURE.to_owned()),
            HostProviderResponse::ListSeats { project, cursor } => {
                match self.resolve_host_project_target(&project, &text).await {
                    Ok(Some(target)) => self
                        .list_host_project_seats(target, cursor)
                        .await
                        .unwrap_or_else(|_| HOST_PROJECT_READ_FAILURE.to_owned()),
                    Ok(None) => HOST_PROJECT_TARGET_FAILURE.to_owned(),
                    Err(_) => HOST_PROJECT_READ_FAILURE.to_owned(),
                }
            }
            HostProviderResponse::ActiveWork { project } => {
                match self.resolve_host_project_target(&project, &text).await {
                    Ok(Some(target)) => self
                        .read_host_project_active_work(target)
                        .await
                        .unwrap_or_else(|_| HOST_PROJECT_READ_FAILURE.to_owned()),
                    Ok(None) => HOST_PROJECT_TARGET_FAILURE.to_owned(),
                    Err(_) => HOST_PROJECT_READ_FAILURE.to_owned(),
                }
            }
            HostProviderResponse::Delegate { project, title } => {
                let title = title.trim().to_owned();
                match self
                    .resolve_host_delegation_target(project.as_deref(), &text, active_projects)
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

    async fn list_active_host_projects(&self) -> Result<String, RuntimeError> {
        let mut offset = 0;
        let mut projects = Vec::new();
        loop {
            let page = self.list_projects(offset, HOST_PROJECT_PAGE_SIZE).await?;
            projects.extend(
                page.projects
                    .into_iter()
                    .filter(|project| project.archived_at.is_none())
                    .map(|project| project.name),
            );
            let Some(next_offset) = page.next_offset else {
                break;
            };
            offset = next_offset;
        }
        if projects.is_empty() {
            return Ok("No active projects.".to_owned());
        }
        let mut short_name_counts = HashMap::new();
        for name in &projects {
            *short_name_counts
                .entry(project_short_name(name).to_owned())
                .or_insert(0usize) += 1;
        }
        let mut output = String::from("Active projects:");
        for name in projects {
            let short_name = project_short_name(&name);
            output.push_str("\n- ");
            output.push_str(&name);
            if short_name_counts
                .get(short_name)
                .copied()
                .unwrap_or_default()
                > 1
            {
                output.push_str(" (short name ");
                output.push_str(short_name);
                output.push_str(" is ambiguous; use the full name)");
            } else {
                output.push_str(" (short name: ");
                output.push_str(short_name);
                output.push(')');
            }
        }
        Ok(output)
    }

    async fn list_host_project_seats(
        &self,
        target: HostProjectTarget,
        cursor: Option<ProjectSeatCursor>,
    ) -> Result<String, RuntimeError> {
        let page = self
            .project_seat_page(target.project, cursor, HOST_PROJECT_PAGE_SIZE)
            .await?;
        let result = serde_json::json!({
            "project": target.name,
            "seats": page.seats.into_iter().map(|seat| serde_json::json!({
                "id": seat.id,
                "name": seat.name,
                "role": seat.role,
                "pod_id": seat.pod
            })).collect::<Vec<_>>(),
            "truncated": page.next_cursor.is_some(),
            "next_cursor": page.next_cursor
        });
        Ok(serde_json::to_string_pretty(&result)
            .unwrap_or_else(|_| HOST_PROJECT_READ_FAILURE.to_owned()))
    }

    async fn read_host_project_active_work(
        &self,
        target: HostProjectTarget,
    ) -> Result<String, RuntimeError> {
        let snapshot = self.project_active_work_snapshot(target.project).await?;
        let result = serde_json::json!({
            "project": target.name,
            "active_work": snapshot
        });
        Ok(serde_json::to_string_pretty(&result)
            .unwrap_or_else(|_| HOST_PROJECT_READ_FAILURE.to_owned()))
    }

    async fn resolve_host_project_target(
        &self,
        project_reference: &str,
        source_user_text: &str,
    ) -> Result<Option<HostProjectTarget>, RuntimeError> {
        if project_reference.trim() != project_reference
            || project_reference.is_empty()
            || !literal_project_name_match(source_user_text, project_reference)
        {
            return Ok(None);
        }
        let mut offset = 0;
        let mut active_projects = Vec::new();
        loop {
            let page = self.list_projects(offset, HOST_PROJECT_PAGE_SIZE).await?;
            active_projects.extend(
                page.projects
                    .into_iter()
                    .filter(|project| project.archived_at.is_none()),
            );
            let Some(next_offset) = page.next_offset else {
                break;
            };
            offset = next_offset;
        }
        let mut full_name_matches = active_projects
            .iter()
            .filter(|project| literal_project_name_match(source_user_text, &project.name))
            .collect::<Vec<_>>();
        if let Some(longest_name) = full_name_matches
            .iter()
            .map(|project| project.name.chars().count())
            .max()
        {
            full_name_matches.retain(|project| project.name.chars().count() == longest_name);
        }
        let project_reference_lowercase = project_reference.to_lowercase();
        let matches = if full_name_matches.is_empty() {
            active_projects
                .iter()
                .filter(|project| {
                    project_short_name(&project.name).to_lowercase() == project_reference_lowercase
                })
                .collect::<Vec<_>>()
        } else {
            full_name_matches
        };
        if matches.len() != 1 {
            return Ok(None);
        }
        let project = matches[0];
        if project.name.to_lowercase() != project_reference_lowercase
            && project_short_name(&project.name).to_lowercase() != project_reference_lowercase
        {
            return Ok(None);
        }
        Ok(Some(HostProjectTarget {
            project: project.id,
            name: project.name.clone(),
        }))
    }

    async fn resolve_host_delegation_target(
        &self,
        project_reference: Option<&str>,
        source_user_text: &str,
        active_projects: Vec<ProjectListItem>,
    ) -> Result<Option<HostDelegationTarget>, RuntimeError> {
        let target = if let Some(project_reference) = project_reference {
            self.resolve_host_project_target(project_reference, source_user_text)
                .await?
        } else if active_projects.len() == 1 {
            let project = active_projects.into_iter().next();
            project.map(|project| HostProjectTarget {
                project: project.id,
                name: project.name,
            })
        } else {
            None
        };
        let Some(target) = target else {
            return Ok(None);
        };
        let designation = self.project_lead_designation(target.project).await?;
        let Some(lead) = designation.seat else {
            return Ok(None);
        };
        Ok(Some(HostDelegationTarget {
            project: target.project,
            name: target.name,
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
    supports_host_tools: bool,
    active_projects: &[ProjectListItem],
) -> Vec<Message> {
    let system_prompt = if supports_host_tools {
        format!(
            "{HOST_PROJECT_SYSTEM_PROMPT}\n\nActive projects:\n{}",
            active_projects
                .iter()
                .map(|project| project.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        )
    } else {
        HOST_CHAT_SYSTEM_PROMPT.to_owned()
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
    supports_host_tools: bool,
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
                if !supports_host_tools {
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
                if !supports_host_tools {
                    if let HostProviderResponse::Text(text) = &completed
                        && !text.trim().is_empty()
                    {
                        runtime.publish_host_conversation_update(
                            command_id,
                            HostConversationStreamUpdate::TextDelta(safe_host_text_response(text)),
                        );
                    }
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
    let arguments = started.arguments?;
    let schema = host_tool_schema(&started.name)?;
    if !crate::tool_schema::tool_arguments_match(&schema.schema, &arguments) {
        let failure = if started.name == HOST_DELEGATION_TOOL_NAME {
            HOST_DELEGATION_ARGUMENT_FAILURE
        } else {
            HOST_PROJECT_ARGUMENT_FAILURE
        };
        return Some(HostProviderResponse::Failure(failure));
    }
    match started.name.as_str() {
        HOST_PROJECT_LIST_TOOL_NAME => Some(HostProviderResponse::ListProjects),
        HOST_PROJECT_SEATS_TOOL_NAME => {
            let project = arguments.get("project")?.as_str()?.to_owned();
            let cursor = serde_json::from_value::<Option<ProjectSeatCursor>>(
                arguments.get("cursor").cloned().unwrap_or(Value::Null),
            )
            .ok()?;
            Some(HostProviderResponse::ListSeats { project, cursor })
        }
        HOST_PROJECT_ACTIVE_WORK_TOOL_NAME => Some(HostProviderResponse::ActiveWork {
            project: arguments.get("project")?.as_str()?.to_owned(),
        }),
        HOST_DELEGATION_TOOL_NAME => {
            let project = arguments
                .get("project")
                .and_then(Value::as_str)
                .map(str::to_owned);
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
                project,
                title: title.to_owned(),
            })
        }
        _ => None,
    }
}

fn host_project_tool_schemas() -> Vec<ToolSchema> {
    let project_list_schema = serde_json::json!({
        "type": "object",
        "properties": {},
        "required": [],
        "additionalProperties": false
    });
    vec![
        make_tool_schema(HOST_PROJECT_LIST_TOOL_NAME, project_list_schema),
        add_project_argument(
            ToolRegistration::project_list_seats(ProjectId::new())
                .schema()
                .clone(),
        ),
        add_project_argument(
            ToolRegistration::project_list_active_work(ProjectId::new())
                .schema()
                .clone(),
        ),
        host_delegation_tool_schema(),
    ]
}

fn host_tool_schema(name: &str) -> Option<ToolSchema> {
    host_project_tool_schemas()
        .into_iter()
        .find(|schema| schema.name == name)
}

fn make_tool_schema(name: &str, schema: Value) -> ToolSchema {
    ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema_hash: ContentHash::sha256(schema.to_string().as_bytes()),
        schema,
    }
}

fn add_project_argument(mut tool: ToolSchema) -> ToolSchema {
    if let Some(object) = tool.schema.as_object_mut() {
        let properties = object
            .entry("properties")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(properties) = properties.as_object_mut() {
            properties.insert(
                "project".to_owned(),
                serde_json::json!({
                    "type": "string",
                    "minLength": 1,
                    "description": "A unique first-word short name from the active project list, or the exact full project name when needed to disambiguate."
                }),
            );
        }
        let required = object
            .entry("required")
            .or_insert_with(|| serde_json::json!([]));
        if let Some(required) = required.as_array_mut()
            && !required
                .iter()
                .any(|value| value.as_str() == Some("project"))
        {
            required.push(Value::String("project".to_owned()));
        }
    }
    tool.schema_hash = ContentHash::sha256(tool.schema.to_string().as_bytes());
    tool
}

fn host_delegation_tool_schema() -> ToolSchema {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "project": {
                "type": "string",
                "minLength": 1,
                "description": "A unique first-word short name from the active project list, or the exact full project name when needed to disambiguate. Omit only when exactly one active project is listed."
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
    make_tool_schema(HOST_DELEGATION_TOOL_NAME, schema)
}

fn project_short_name(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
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
