//! Provider stream event assembly and protocol validation for Runtime generations.

use super::{
    AttemptId, ContextUsageSnapshot, ContextUsageState, Provider, ProviderError, ProviderEvent,
    ProviderRequest, ProviderStream, ProvisionalOutput, RunId, Runtime, RuntimeError, TokenUsage,
    ToolCall, ToolCallId, provider_error_class::provider_error_class,
};
use futures_util::StreamExt;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Silence before the chat says so. Long enough that an ordinary reply never shows it.
const QUIET_NOTICE_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

pub(super) struct ProviderTurn {
    pub(super) text: String,
    /// The readable reasoning summary the model shared before this output.
    pub(super) reasoning: String,
    pub(super) tokens: Option<TokenUsage>,
    pub(super) tool_calls: Vec<ToolCall>,
    pub(super) unrequested_tool_calls: Vec<ToolCallId>,
    /// True once provider text or tool-call activity has begun.
    pub(super) activity_started: bool,
}

pub(super) struct StreamPublication {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) provisional_events: Option<mpsc::Sender<ProvisionalOutput>>,
    active: Option<Arc<crate::ActiveRun>>,
    snapshot: Arc<Mutex<Option<ProvisionalOutput>>>,
    sequence: Arc<std::sync::atomic::AtomicU64>,
}

impl StreamPublication {
    fn context_usage(&self, runtime: &Runtime) -> ContextUsageState {
        self.active
            .as_ref()
            .and_then(|active| runtime.context_usage(active.owner))
            .map_or(ContextUsageState::Unknown, |(_, usage)| usage)
    }
}

struct StartedToolCall {
    provider_call_id: hull_core::ProviderCallId,
    name: String,
    argument_fragments: String,
    complete: Option<ToolCall>,
    not_requested: bool,
}

impl Runtime {
    #[tracing::instrument(
        name = "runtime.provider_call",
        skip_all,
        fields(
            run_id = %run,
            attempt_id = %attempt,
            route_id = %request.route().id.as_str(),
            provider_id = %request.route().provider.as_str(),
            model = %request.route().model,
            max_output_tokens = ?request.max_output_tokens(),
        )
    )]
    pub(super) async fn run_provider(
        &self,
        run: RunId,
        attempt: AttemptId,
        adapter: Arc<dyn Provider>,
        request: ProviderRequest,
        cancellation: CancellationToken,
        publish_provisional: bool,
    ) -> Result<ProviderTurn, (RuntimeError, Box<ProviderTurn>)> {
        let active = self
            .inner
            .active
            .lock()
            .ok()
            .and_then(|runs| runs.get(&run).cloned());
        let publication = publish_provisional.then(|| StreamPublication {
            run,
            attempt,
            provisional_events: active
                .as_ref()
                .and_then(|run| run.provisional_events.clone()),
            active: active.clone(),
            snapshot: active.as_ref().map_or_else(
                || Arc::new(Mutex::new(None)),
                |run| run.live_response.clone(),
            ),
            sequence: active.as_ref().map_or_else(
                || Arc::new(std::sync::atomic::AtomicU64::new(0)),
                |run| run.output_sequence.clone(),
            ),
        });
        self.collect_provider_stream(adapter, request, cancellation, publication, None, false)
            .await
    }

    /// Waits on the provider, saying so in the chat once nothing has arrived for a while.
    async fn saying_when_quiet<T>(&self, run: RunId, wait: impl Future<Output = T>) -> T {
        let mut wait = std::pin::pin!(wait);
        if let Ok(value) = tokio::time::timeout(QUIET_NOTICE_AFTER, &mut wait).await {
            return value;
        }
        self.inner.tool_activity.set_provider_status(
            run,
            Some("Nothing from the provider for over a minute. Still waiting.".to_owned()),
        );
        let value = wait.await;
        self.inner.tool_activity.set_provider_status(run, None);
        value
    }

    async fn publish_provisional(
        &self,
        publication: &StreamPublication,
        cancellation: &CancellationToken,
        output: ProvisionalOutput,
    ) {
        {
            let mut snapshot = publication
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(snapshot) = snapshot.as_mut() {
                snapshot.sequence = output.sequence;
                if output.context_usage.is_some() {
                    snapshot.context_usage.clone_from(&output.context_usage);
                }
            }
        }
        if let Some(active) = &publication.active {
            active.wake_response_observer();
        }
        if let Some(events) = &publication.provisional_events {
            tokio::select! {
                biased;
                () = cancellation.cancelled() => {},
                result = events.send(output.clone()) => {
                    // Closing the App view drops provisional output without cancelling the run.
                    if let Err(event) = result {
                        drop(event.0);
                    }
                }
            }
        }
    }

    pub(super) async fn collect_provider_stream(
        &self,
        adapter: Arc<dyn Provider>,
        request: ProviderRequest,
        cancellation: CancellationToken,
        publication: Option<StreamPublication>,
        max_text_bytes: Option<usize>,
        reject_tools: bool,
    ) -> Result<ProviderTurn, (RuntimeError, Box<ProviderTurn>)> {
        let snapshot = publication.as_ref().map_or_else(
            || Arc::new(Mutex::new(None)),
            |value| value.snapshot.clone(),
        );
        let (run, attempt) = publication
            .as_ref()
            .map_or((RunId::new(), AttemptId::FIRST), |value| {
                (value.run, value.attempt)
            });
        *snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ProvisionalOutput {
            starts_response: true,
            run,
            attempt,
            sequence: publication.as_ref().map_or(0, |value| {
                value.sequence.load(std::sync::atomic::Ordering::Relaxed)
            }),
            text: String::new(),
            reasoning: String::new(),
            context_usage: None,
        });
        let started = std::time::Instant::now();
        tracing::info!(name: "hull.timing.provider_stream_started", stage = "provider_stream", "provider request started");
        let mut result = self
            .collect_provider_stream_inner(
                adapter,
                request,
                cancellation,
                publication,
                max_text_bytes,
                reject_tools,
                snapshot.clone(),
            )
            .await;
        tracing::info!(name: "hull.timing.provider_stream_finished",
            stage = "provider_stream",
            elapsed_ms = started.elapsed().as_millis(),
            success = result.is_ok(),
            "provider request finished"
        );
        let snapshot = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (text, reasoning) = snapshot.as_ref().map_or_else(
            || (String::new(), String::new()),
            |value| (value.text.clone(), value.reasoning.clone()),
        );
        let turn = match &mut result {
            Ok(turn) => turn,
            Err((_, turn)) => turn.as_mut(),
        };
        turn.text = text;
        turn.reasoning = reasoning;
        result
    }

    #[expect(
        clippy::too_many_lines,
        clippy::too_many_arguments,
        reason = "Provider events form one stream protocol state machine."
    )]
    async fn collect_provider_stream_inner(
        &self,
        adapter: Arc<dyn Provider>,
        request: ProviderRequest,
        cancellation: CancellationToken,
        publication: Option<StreamPublication>,
        max_text_bytes: Option<usize>,
        reject_tools: bool,
        snapshot: Arc<Mutex<Option<ProvisionalOutput>>>,
    ) -> Result<ProviderTurn, (RuntimeError, Box<ProviderTurn>)> {
        let request_output = request.max_output_tokens();
        let route_id = request.route().id.clone();
        let route = request.route().clone();
        let mut sequence = 0_u64;
        let mut first = true;
        if let Some(publication) = &publication {
            sequence = publication
                .sequence
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            self.publish_provisional(
                publication,
                &cancellation,
                ProvisionalOutput {
                    starts_response: std::mem::take(&mut first),
                    run: publication.run,
                    attempt: publication.attempt,
                    sequence,
                    text: String::new(),
                    reasoning: String::new(),
                    context_usage: Some(publication.context_usage(self)),
                },
            )
            .await;
        }
        // Only a published reply has a chat to tell; other requests match no run.
        let run = publication
            .as_ref()
            .map_or_else(RunId::new, |value| value.run);
        let started = std::time::Instant::now();
        let stream: ProviderStream = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), Box::new(empty_turn()))),
            result = self.saying_when_quiet(run, adapter.stream(request, cancellation.clone())) => match result {
                Ok(stream) => stream,
                Err(error) => {
                    tracing::warn!(
                        name: "hull.timing.provider_failed",
                        reason = provider_error_class(&error),
                        elapsed_ms = started.elapsed().as_millis(),
                        "provider call failed to start"
                    );
                    return Err((RuntimeError::Provider(error), Box::new(empty_turn())));
                }
            }
        };
        let mut stream = stream;
        let mut turn = empty_turn();
        let mut completed = false;
        let mut pending = BTreeMap::<u32, StartedToolCall>::new();
        let mut reasoning = Vec::new();
        loop {
            let next = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), Box::new(turn))),
                item = self.saying_when_quiet(run, stream.next()) => item,
            };
            if !turn.activity_started && matches!(&next, Some(Ok(event)) if event.starts_answer()) {
                turn.activity_started = true;
                tracing::info!(name: "hull.timing.provider_first_output",
                    stage = "provider_first_output",
                    elapsed_ms = started.elapsed().as_millis(),
                    "provider output started"
                );
            }
            match next {
                Some(Ok(
                    event @ (ProviderEvent::TextDelta(_) | ProviderEvent::ReasoningSummaryDelta(_)),
                )) => {
                    let (delta, is_text) = match event {
                        ProviderEvent::TextDelta(delta) => (delta, true),
                        ProviderEvent::ReasoningSummaryDelta(delta) => (delta, false),
                        _ => continue,
                    };
                    sequence = publication
                        .as_ref()
                        .map_or(sequence.saturating_add(1), |value| {
                            value
                                .sequence
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                                + 1
                        });
                    {
                        let mut state = snapshot
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let Some(state) = state.as_mut() else {
                            return Err((RuntimeError::StoreWorkerFailed, Box::new(turn)));
                        };
                        if is_text
                            && max_text_bytes.is_some_and(|limit| {
                                delta.len() > limit.saturating_sub(state.text.len())
                            })
                        {
                            cancellation.cancel();
                            return Err((
                                RuntimeError::ProviderOutputLimitExceeded,
                                Box::new(turn),
                            ));
                        }
                        if is_text {
                            state.text.push_str(&delta);
                        } else {
                            state.reasoning.push_str(&delta);
                        }
                        state.sequence = sequence;
                    }
                    if let Some(publication) = &publication {
                        let (text, reasoning) = if is_text {
                            (delta, String::new())
                        } else {
                            (String::new(), delta)
                        };
                        self.publish_provisional(
                            publication,
                            &cancellation,
                            ProvisionalOutput {
                                starts_response: std::mem::take(&mut first),
                                run: publication.run,
                                attempt: publication.attempt,
                                sequence,
                                text,
                                reasoning,
                                context_usage: None,
                            },
                        )
                        .await;
                    }
                }
                Some(Ok(ProviderEvent::Usage(usage))) => turn.tokens = Some(usage),
                Some(Ok(ProviderEvent::ReasoningItem(item))) => reasoning.push(item),
                Some(Ok(ProviderEvent::RateLimitWindow(window))) => {
                    self.observe_rate_limit_window(&route_id, window);
                }
                Some(Ok(ProviderEvent::ToolCallStarted { .. })) if reject_tools => {
                    cancellation.cancel();
                    return Err((RuntimeError::InvalidUserModelRewriteOutput, Box::new(turn)));
                }
                Some(Ok(ProviderEvent::ToolCallStarted {
                    index,
                    provider_call_id,
                    name,
                })) => {
                    if name.trim().is_empty()
                        || pending
                            .values()
                            .any(|started| started.provider_call_id == provider_call_id)
                        || pending
                            .insert(
                                index,
                                StartedToolCall {
                                    provider_call_id,
                                    name,
                                    argument_fragments: String::new(),
                                    complete: None,
                                    not_requested: false,
                                },
                            )
                            .is_some()
                    {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    }
                }
                Some(Ok(ProviderEvent::ToolCallNotRequested { index })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    };
                    if started.not_requested || started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    }
                    started.not_requested = true;
                }
                Some(Ok(ProviderEvent::ToolCallArgumentsDelta { index, fragment })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    };
                    if started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    }
                    started.argument_fragments.push_str(&fragment);
                }
                Some(Ok(ProviderEvent::ToolCallComplete {
                    index,
                    provider_call_id,
                    name,
                    wire_name,
                    arguments,
                })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    };
                    if started.complete.is_some()
                        || started.provider_call_id != provider_call_id
                        || started.name != name
                    {
                        return Err((
                            RuntimeError::Provider(ProviderError::MalformedToolCall),
                            Box::new(turn),
                        ));
                    }
                    if !started.argument_fragments.is_empty() {
                        let Ok(fragment_arguments) =
                            serde_json::from_str::<serde_json::Value>(&started.argument_fragments)
                        else {
                            return Err((
                                RuntimeError::Provider(ProviderError::MalformedToolCall),
                                Box::new(turn),
                            ));
                        };
                        if fragment_arguments != arguments {
                            return Err((
                                RuntimeError::Provider(ProviderError::MalformedToolCall),
                                Box::new(turn),
                            ));
                        }
                    }
                    let call = match ToolCall::new(ToolCallId::new(), name, arguments).map(|call| {
                        call.with_provider_call_id(provider_call_id)
                            .with_provider_wire_name(wire_name)
                            .with_provider_reasoning(std::mem::take(&mut reasoning))
                    }) {
                        Ok(call) => call,
                        Err(_invalid_name) => {
                            return Err((
                                RuntimeError::Provider(ProviderError::MalformedToolCall),
                                Box::new(turn),
                            ));
                        }
                    };
                    started.complete = Some(call);
                }
                Some(Ok(ProviderEvent::Completed)) => {
                    completed = true;
                    break;
                }
                Some(Ok(ProviderEvent::Incomplete)) => {
                    return Err((
                        RuntimeError::Provider(ProviderError::IncompleteResponse),
                        Box::new(turn),
                    ));
                }
                Some(Err(error)) => {
                    tracing::warn!(
                        name: "hull.timing.provider_failed",
                        reason = provider_error_class(&error),
                        elapsed_ms = started.elapsed().as_millis(),
                        "provider stream failed"
                    );
                    return Err((RuntimeError::Provider(error), Box::new(turn)));
                }
                Some(Ok(_)) => {
                    return Err((
                        RuntimeError::Provider(ProviderError::UnsupportedCapability),
                        Box::new(turn),
                    ));
                }
                None => break,
            }
        }
        if completed {
            for mut started in pending.into_values() {
                let Some(call) = started.complete.take() else {
                    return Err((
                        RuntimeError::Provider(ProviderError::UnfinishedToolCall),
                        Box::new(turn),
                    ));
                };
                if started.not_requested {
                    turn.unrequested_tool_calls.push(call.id());
                }
                turn.tool_calls.push(call);
            }
            if let Some(publication) = &publication {
                sequence = publication
                    .sequence
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    + 1;
                // A missing or partial report says nothing about the last valid reading.
                if let Some(tokens) = turn.tokens.filter(|usage| usage.context_total.is_some())
                    && let Some(active) = &publication.active
                    && self
                        .reads_selected_model(
                            active.project,
                            active.owner,
                            route.id.as_str(),
                            &route.model,
                        )
                        .await
                        .unwrap_or_else(|error| {
                            tracing::warn!(%error, "could not check the seat's selected model");
                            false
                        })
                {
                    let context_window_tokens = self
                        .route_model_limits(&route)
                        .await
                        .map(|limits| limits.context_window);
                    let usage = ContextUsageState::Reported(Arc::new(ContextUsageSnapshot {
                        tokens,
                        context_window_tokens,
                        request_output,
                        route: route.id,
                        model: route.model,
                    }));
                    if let Ok(mut readings) = self.inner.context_usage.lock() {
                        readings.insert(active.owner, (publication.run, usage));
                    }
                }
                self.publish_provisional(
                    publication,
                    &cancellation,
                    ProvisionalOutput {
                        starts_response: std::mem::take(&mut first),
                        run: publication.run,
                        attempt: publication.attempt,
                        sequence,
                        text: String::new(),
                        reasoning: String::new(),
                        context_usage: Some(publication.context_usage(self)),
                    },
                )
                .await;
            }
            Ok(turn)
        } else {
            let error = if pending.is_empty() {
                ProviderError::StreamEnded {
                    after_activity: turn.activity_started,
                }
            } else {
                ProviderError::StreamEndedDuringToolCall
            };
            tracing::warn!(
                name: "hull.timing.provider_failed",
                reason = provider_error_class(&error),
                elapsed_ms = started.elapsed().as_millis(),
                "provider stream ended early"
            );
            Err((RuntimeError::Provider(error), Box::new(turn)))
        }
    }
}

fn empty_turn() -> ProviderTurn {
    ProviderTurn {
        text: String::new(),
        reasoning: String::new(),
        tokens: None,
        tool_calls: Vec::new(),
        unrequested_tool_calls: Vec::new(),
        activity_started: false,
    }
}
