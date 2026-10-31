//! Host-scoped plain-text conversation admission and provider dispatch.
//!
//! Transport RunId/AttemptId values are ephemeral provider correlation only. This path never
//! creates project runs, events, transcripts, tools, or project authorization.

use crate::{ProviderEvent, ProviderRequest, Runtime, RuntimeError};
use futures_util::StreamExt;
use hull_core::{AttemptId, CommandId, ContentBlock, Message, MessageId, Role, RunId};
use hull_store::{
    HostConversationDraft, HostConversationTurn, HostConversationTurnRecovery,
    HostConversationTurnState,
};
use tokio_util::sync::CancellationToken;

#[path = "host_conversation/stream.rs"]
mod stream;
pub use stream::{HostConversationStreamEvent, HostConversationStreamUpdate};

const HOST_SYSTEM_PROMPT: &str = "You are Hull, the app-wide assistant. You can have a general conversation, but you cannot access projects, files, seats, or tools from this conversation. Do not claim to have taken project actions.";
const NO_PROVIDER_FAILURE: &str =
    "No provider is configured. Connect a provider in Settings, then try again.";
const EMPTY_REPLY_FAILURE: &str = "The provider returned no reply. Try sending a new message.";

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

        let history = self
            .store_call(|store| store.host_conversation_history())
            .await?;
        let messages = host_messages(history, command_id, text);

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
            completed_host_response(stream, &cancellation, self, command_id, sequence).await
        else {
            return mark_uncertain_and_load(self, command_id).await;
        };
        if !response.trim().is_empty() {
            let answer = response.trim().to_owned();
            let turn = self
                .store_call(move |store| store.complete_host_conversation_turn(command_id, &answer))
                .await?;
            return Ok(turn);
        }
        let failure = EMPTY_REPLY_FAILURE.to_owned();
        let turn = self
            .store_call(move |store| store.fail_host_conversation_turn(command_id, &failure))
            .await?;
        Ok(turn)
    }
}

fn host_messages(
    history: Vec<HostConversationTurn>,
    command_id: CommandId,
    text: String,
) -> Vec<Message> {
    let mut messages = vec![text_message(Role::System, HOST_SYSTEM_PROMPT.to_owned())];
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
) -> Option<String> {
    let mut response = String::new();
    while let Some(event) = tokio::select! {
        () = cancellation.cancelled() => None,
        event = stream.next() => event,
    } {
        match event {
            Ok(ProviderEvent::TextDelta(delta)) => {
                response.push_str(&delta);
                runtime.publish_host_conversation_update(
                    command_id,
                    sequence,
                    HostConversationStreamUpdate::TextDelta(delta),
                );
            }
            Ok(ProviderEvent::Completed) => return Some(response),
            // Host conversation intentionally has no tool dispatch path.
            Ok(ProviderEvent::Usage(_) | ProviderEvent::RateLimitWindow(_)) => {}
            Ok(_) | Err(_) => return None,
        }
    }
    None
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
        Arc,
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

        let first = events.recv().await.unwrap();
        let second = events.recv().await.unwrap();
        let terminal = events.recv().await.unwrap();
        assert_eq!(
            [first.sequence, second.sequence, terminal.sequence],
            [1, 2, 3]
        );
        assert!(
            [first.command_id, second.command_id, terminal.command_id]
                .into_iter()
                .all(|id| id == command_id)
        );
        assert_eq!(
            [first.update, second.update],
            [
                HostConversationStreamUpdate::TextDelta("Hello".into()),
                HostConversationStreamUpdate::TextDelta(" world".into()),
            ]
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

        let provisional = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            provisional.update,
            HostConversationStreamUpdate::TextDelta("partial".into())
        );
        cancellation.cancel();

        let submitted = send.await.unwrap().unwrap();
        assert_eq!(submitted.turn.state, HostConversationTurnState::Uncertain);
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(terminal.command_id, command_id);
        assert!(terminal.sequence > provisional.sequence);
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
    async fn failed_host_stream_settles_as_uncertain_after_provisional_text() {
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

        let provisional = events.recv().await.unwrap();
        let terminal = events.recv().await.unwrap();
        assert_eq!(
            provisional.update,
            HostConversationStreamUpdate::TextDelta("partial".into())
        );
        assert_eq!(terminal.command_id, command_id);
        assert!(terminal.sequence > provisional.sequence);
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
        for _ in 0..3 {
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
