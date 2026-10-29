//! Host-scoped plain-text conversation admission and provider dispatch.
//!
//! Transport RunId/AttemptId values are ephemeral provider correlation only. This path never
//! creates project runs, events, transcripts, tools, or project authorization.

use crate::{ProviderEvent, ProviderRequest, Runtime, RuntimeError};
use futures_util::StreamExt;
use hull_core::{AttemptId, CommandId, ContentBlock, Message, MessageId, Role, RunId};
use hull_store::{HostConversationTurn, HostConversationTurnState};
use tokio_util::sync::CancellationToken;

const HOST_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You can have a general conversation, but you cannot access projects, files, seats, or tools from this conversation. Do not claim to have taken project actions.";
const NO_PROVIDER_FAILURE: &str =
    "No provider is configured. Connect a provider in Settings, then try again.";
const PROVIDER_FAILURE: &str = "The provider could not complete this reply. Check the provider connection in Settings, then send a new message.";
const EMPTY_REPLY_FAILURE: &str = "The provider returned no reply. Try sending a new message.";

/// Result of a host-conversation submission. `admitted_new` is false for a durable replay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostConversationSubmission {
    pub turn: HostConversationTurn,
    pub admitted_new: bool,
}

impl Runtime {
    /// Loads the host-only transcript without creating or selecting a project context.
    pub async fn host_conversation_history(
        &self,
    ) -> Result<Vec<HostConversationTurn>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(|store| store.host_conversation_history())
            .await
    }

    /// Call once after opening the host Store. Turns whose provider outcome was interrupted by a
    /// prior process are marked uncertain and are never automatically redispatched.
    pub async fn recover_host_conversation_after_restart(&self) -> Result<usize, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(|store| store.recover_pending_host_conversation_turns())
            .await
    }

    /// Persists a host-only turn before dispatch. Replayed commands never dispatch a second time.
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
            return Ok(HostConversationSubmission {
                turn: failed,
                admitted_new,
            });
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
            return Ok(HostConversationSubmission {
                turn: failed,
                admitted_new,
            });
        }

        let history = self
            .store_call(|store| store.host_conversation_history())
            .await?;
        let mut messages = vec![Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: HOST_SYSTEM_PROMPT.to_owned(),
            }],
        )];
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

        // These IDs satisfy the existing provider transport contract only. They are not admitted
        // to Store and must never be interpreted as project execution identities.
        let request = ProviderRequest::new(
            RunId::new(),
            AttemptId::new(),
            route,
            messages,
            Vec::new(),
            None,
        );
        let mut stream = match tokio::select! {
            _ = cancellation.cancelled() => None,
            result = provider.adapter.stream(request, cancellation.clone()) => result.ok(),
        } {
            Some(stream) => stream,
            None => {
                if cancellation.is_cancelled() {
                    let turn = mark_uncertain_and_load(self, command_id).await?;
                    return Ok(HostConversationSubmission { turn, admitted_new });
                }
                let failure = PROVIDER_FAILURE.to_owned();
                let failed = self
                    .store_call(move |store| {
                        store.fail_host_conversation_turn(command_id, &failure)
                    })
                    .await?;
                return Ok(HostConversationSubmission {
                    turn: failed,
                    admitted_new,
                });
            }
        };
        let mut response = String::new();
        let mut completed = false;
        let mut cancelled = false;
        while let Some(event) = tokio::select! {
            _ = cancellation.cancelled() => {
                cancelled = true;
                None
            },
            event = stream.next() => event,
        } {
            match event {
                Ok(ProviderEvent::TextDelta(delta)) => response.push_str(&delta),
                Ok(ProviderEvent::Completed) => {
                    completed = true;
                    break;
                }
                // Host conversation intentionally has no tool dispatch path.
                Ok(ProviderEvent::Usage(_) | ProviderEvent::RateLimitWindow(_)) => {}
                Ok(_) | Err(_) => break,
            }
        }
        if cancelled {
            let turn = mark_uncertain_and_load(self, command_id).await?;
            return Ok(HostConversationSubmission { turn, admitted_new });
        }
        if completed && !response.trim().is_empty() {
            let answer = response.trim().to_owned();
            let turn = self
                .store_call(move |store| store.complete_host_conversation_turn(command_id, &answer))
                .await?;
            return Ok(HostConversationSubmission { turn, admitted_new });
        }
        let failure = if completed {
            EMPTY_REPLY_FAILURE
        } else {
            PROVIDER_FAILURE
        }
        .to_owned();
        let turn = self
            .store_call(move |store| store.fail_host_conversation_turn(command_id, &failure))
            .await?;
        Ok(HostConversationSubmission { turn, admitted_new })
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
