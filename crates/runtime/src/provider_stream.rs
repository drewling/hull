//! Provider stream event assembly and protocol validation for Runtime generations.

use super::{
    AttemptId, ContextUsageSnapshot, ContextUsageState, Provider, ProviderEffort, ProviderError,
    ProviderEvent, ProviderRequest, ProviderStream, ProvisionalOutput, Route, RunId, Runtime,
    RuntimeError, TokenUsage, ToolCall, ToolCallId, provider_error_class::provider_error_class,
};
use futures_util::StreamExt;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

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

struct StartedToolCall {
    provider_call_id: hull_core::ProviderCallId,
    name: String,
    argument_fragments: String,
    complete: Option<ToolCall>,
    not_requested: bool,
}

impl Runtime {
    #[expect(
        clippy::too_many_arguments,
        reason = "Existing run dispatch carries the provider, run and seat context."
    )]
    #[tracing::instrument(
        name = "runtime.provider_call",
        skip_all,
        fields(
            run_id = %run,
            attempt_id = %attempt,
            route_id = %route.id.as_str(),
            provider_id = %route.provider.as_str(),
            model = %route.model,
            max_output_tokens,
        )
    )]
    pub(super) async fn run_provider(
        &self,
        run: RunId,
        attempt: AttemptId,
        route: Route,
        adapter: Arc<dyn Provider>,
        messages: Vec<hull_core::Message>,
        tools: Arc<[hull_core::ToolSchema]>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        cancellation: CancellationToken,
        publish_provisional: bool,
        dispatch_context: (Option<hull_core::ProjectId>, hull_core::SeatId),
        include_saved_plan: bool,
        loaded_images: &[(hull_core::ArtifactRef, Arc<[u8]>)],
    ) -> Result<ProviderTurn, (RuntimeError, Box<ProviderTurn>)> {
        let mut messages = match crate::provider_dispatch::prepare_dispatch(
            self,
            messages,
            include_saved_plan,
            publish_provisional,
        )
        .await
        {
            Ok(messages) => messages,
            Err(error) => return Err((error, Box::new(empty_turn()))),
        };
        self.project_images_for_route(&route, &mut messages).await;
        let images = match self
            .load_request_attachments(&*adapter, &route, &messages, loaded_images)
            .await
        {
            Ok(images) => images,
            Err(error) => return Err((error, Box::new(empty_turn()))),
        };
        let local_file_paths = messages
            .iter()
            .flat_map(|message| message.content())
            .filter_map(|block| match block {
                hull_core::ContentBlock::File { artifact, .. }
                    if artifact.media_type.as_deref()
                        == Some(crate::LOCAL_FILE_ATTACHMENT_MEDIA_TYPE) =>
                {
                    Some((artifact.clone(), self.attachment_path(artifact)))
                }
                _ => None,
            })
            .collect();
        let request = ProviderRequest::new(route, messages, tools, max_output_tokens)
            .with_cache_key(dispatch_context.1.to_string())
            .with_effort(effort)
            .with_images(images)
            .with_local_file_paths(local_file_paths);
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
                    snapshot.context_usage = output.context_usage;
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
                    context_usage: Some(ContextUsageState::Unknown),
                },
            )
            .await;
        }
        let stream: ProviderStream = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), Box::new(empty_turn()))),
            result = adapter.stream(request, cancellation.clone()) => match result {
                Ok(stream) => stream,
                Err(error) => {
                    tracing::warn!(
                        failure_class = provider_error_class(&error),
                        provider_error = %error,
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
                item = stream.next() => item,
            };
            match next {
                Some(Ok(ProviderEvent::TextDelta(delta))) => {
                    sequence = publication
                        .as_ref()
                        .map_or(sequence.saturating_add(1), |value| {
                            value
                                .sequence
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                                + 1
                        });
                    turn.activity_started |= !delta.is_empty();
                    {
                        let mut state = snapshot
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let Some(state) = state.as_mut() else {
                            return Err((RuntimeError::StoreWorkerFailed, Box::new(turn)));
                        };
                        if max_text_bytes.is_some_and(|limit| {
                            delta.len() > limit.saturating_sub(state.text.len())
                        }) {
                            cancellation.cancel();
                            return Err((
                                RuntimeError::ProviderOutputLimitExceeded,
                                Box::new(turn),
                            ));
                        }
                        state.text.push_str(&delta);
                        state.sequence = sequence;
                    }
                    if let Some(publication) = &publication {
                        self.publish_provisional(
                            publication,
                            &cancellation,
                            ProvisionalOutput {
                                starts_response: std::mem::take(&mut first),
                                run: publication.run,
                                attempt: publication.attempt,
                                sequence,
                                text: delta,
                                reasoning: String::new(),
                                context_usage: None,
                            },
                        )
                        .await;
                    }
                }
                Some(Ok(ProviderEvent::ReasoningSummaryDelta(delta))) => {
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
                        state.reasoning.push_str(&delta);
                        state.sequence = sequence;
                    }
                    if let Some(publication) = &publication {
                        self.publish_provisional(
                            publication,
                            &cancellation,
                            ProvisionalOutput {
                                starts_response: std::mem::take(&mut first),
                                run: publication.run,
                                attempt: publication.attempt,
                                sequence,
                                text: String::new(),
                                reasoning: delta,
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
                    turn.activity_started = true;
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
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    }
                }
                Some(Ok(ProviderEvent::ToolCallNotRequested { index })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    };
                    if started.not_requested || started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    }
                    started.not_requested = true;
                }
                Some(Ok(ProviderEvent::ToolCallArgumentsDelta { index, fragment })) => {
                    turn.activity_started = true;
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    };
                    if started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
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
                    turn.activity_started = true;
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    };
                    if started.complete.is_some()
                        || started.provider_call_id != provider_call_id
                        || started.name != name
                    {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    }
                    if !started.argument_fragments.is_empty() {
                        let Ok(fragment_arguments) =
                            serde_json::from_str::<serde_json::Value>(&started.argument_fragments)
                        else {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Box::new(turn),
                            ));
                        };
                        if fragment_arguments != arguments {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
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
                                RuntimeError::Provider(ProviderError::Protocol),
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
                        RuntimeError::Provider(ProviderError::Protocol),
                        Box::new(turn),
                    ));
                }
                Some(Err(error)) => {
                    tracing::warn!(
                        failure_class = provider_error_class(&error),
                        provider_error = %error,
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
                        RuntimeError::Provider(ProviderError::Protocol),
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
                let usage = turn.tokens.filter(|usage| {
                    usage.input > 0
                        || usage.cache_read.is_some()
                        || usage.cache_write.is_some()
                        || usage.cache_write_details.is_some()
                });
                let context_usage = match usage {
                    None => ContextUsageState::Unknown,
                    Some(tokens) => ContextUsageState::Reported(ContextUsageSnapshot {
                        tokens,
                        context_window_tokens: self
                            .route_model_limits(&route)
                            .await
                            .map(|limits| limits.context_window),
                    }),
                };
                if let Some(active) = &publication.active
                    && let Ok(mut readings) = self.inner.context_usage.lock()
                {
                    readings.insert(active.owner, (publication.run, context_usage));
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
                        context_usage: Some(context_usage),
                    },
                )
                .await;
            }
            Ok(turn)
        } else {
            Err((
                RuntimeError::Provider(ProviderError::Protocol),
                Box::new(turn),
            ))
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
