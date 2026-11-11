//! Provider stream event assembly and protocol validation for Runtime generations.

use super::{
    AttemptId, Provider, ProviderEffort, ProviderError, ProviderEvent, ProviderRequest,
    ProviderStream, ProvisionalOutput, Route, RunId, Runtime, RuntimeError, TokenUsage, ToolCall,
    ToolCallId, provider_error_class::provider_error_class,
};
use futures_util::StreamExt;
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderTurn {
    pub(super) text: String,
    pub(super) tokens: Option<TokenUsage>,
    pub(super) tool_calls: Vec<ToolCall>,
    pub(super) unrequested_tool_calls: Vec<ToolCallId>,
    /// True once provider text or tool-call activity has begun.
    pub(super) activity_started: bool,
    /// True once the provider has started, streamed, or completed any tool call.
    pub(super) tool_activity_started: bool,
}

struct StartedToolCall {
    provider_call_id: hull_core::ProviderCallId,
    name: String,
    argument_fragments: String,
    complete: Option<ToolCall>,
    not_requested: bool,
}

impl Runtime {
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Provider event ordering, correlation checks and partial-usage preservation are one stream protocol state machine."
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
        tools: Vec<hull_core::ToolSchema>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        cancellation: CancellationToken,
        publish_provisional: bool,
        dispatch_context: crate::provider_dispatch::ProviderDispatchContext,
        include_saved_plan: bool,
    ) -> Result<ProviderTurn, (RuntimeError, Option<Box<ProviderTurn>>)> {
        let messages = match crate::provider_dispatch::prepare_dispatch(
            self,
            messages,
            &dispatch_context,
            include_saved_plan,
        )
        .await
        {
            Ok(messages) => messages,
            Err(error) => return Err((error, None)),
        };
        let route_id = route.id.clone();
        let request = ProviderRequest::new(route.clone(), messages, tools, max_output_tokens)
            .with_effort(effort);
        let stream: ProviderStream = tokio::select! {
            () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), None)),
            result = adapter.stream(request, cancellation.clone()) => match result {
                Ok(stream) => stream,
                Err(error) => {
                    tracing::warn!(
                        failure_class = provider_error_class(&error),
                        provider_error = %error,
                        "provider call failed to start"
                    );
                    return Err((RuntimeError::Provider(error), None));
                }
            }
        };
        let mut stream = stream;
        let mut turn = ProviderTurn {
            text: String::new(),
            tokens: None,
            tool_calls: Vec::new(),
            unrequested_tool_calls: Vec::new(),
            activity_started: false,
            tool_activity_started: false,
        };
        // Each call replaces the previous response measurement, even without reported usage.
        let mut sequence = 1_u64;
        self.inner
            .provisional
            .send(ProvisionalOutput {
                run,
                attempt,
                sequence,
                text: String::new(),
                context_usage: Some(crate::ContextUsage::default()),
            })
            .ok(); // Views may drop their provisional receivers during navigation.
        let mut completed = false;
        let mut pending = BTreeMap::<u32, StartedToolCall>::new();
        loop {
            let next = tokio::select! {
                () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), Some(Box::new(turn)))),
                item = stream.next() => item,
            };
            match next {
                Some(Ok(ProviderEvent::TextDelta(delta))) => {
                    sequence = sequence.saturating_add(1);
                    turn.activity_started |= !delta.is_empty();
                    turn.text.push_str(&delta);
                    if publish_provisional {
                        self.inner
                            .provisional
                            .send(ProvisionalOutput {
                                run,
                                attempt,
                                sequence,
                                text: delta,
                                context_usage: None,
                            })
                            .ok(); // A dropped view no longer needs streamed text.
                    }
                }
                Some(Ok(ProviderEvent::Usage(usage))) => {
                    turn.tokens = Some(usage);
                    sequence = sequence.saturating_add(1);
                    self.inner
                        .provisional
                        .send(ProvisionalOutput {
                            run,
                            attempt,
                            sequence,
                            text: String::new(),
                            context_usage: Some(crate::provider_usage::context_usage(
                                route.provider.as_str(),
                                &route.model,
                                usage,
                            )),
                        })
                        .ok(); // Usage remains durable when no view is subscribed.
                }
                Some(Ok(ProviderEvent::RateLimitWindow(window))) => {
                    self.observe_rate_limit_window(&route_id, window);
                }
                Some(Ok(ProviderEvent::ToolCallStarted {
                    index,
                    provider_call_id,
                    name,
                })) => {
                    turn.activity_started = true;
                    turn.tool_activity_started = true;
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
                            Some(Box::new(turn)),
                        ));
                    }
                }
                Some(Ok(ProviderEvent::ToolCallNotRequested { index })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Some(Box::new(turn)),
                        ));
                    };
                    if started.not_requested || started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Some(Box::new(turn)),
                        ));
                    }
                    started.not_requested = true;
                }
                Some(Ok(ProviderEvent::ToolCallArgumentsDelta { index, fragment })) => {
                    turn.activity_started = true;
                    turn.tool_activity_started = true;
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Some(Box::new(turn)),
                        ));
                    };
                    if started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Some(Box::new(turn)),
                        ));
                    }
                    started.argument_fragments.push_str(&fragment);
                }
                Some(Ok(ProviderEvent::ToolCallComplete {
                    index,
                    provider_call_id,
                    name,
                    arguments,
                })) => {
                    turn.activity_started = true;
                    turn.tool_activity_started = true;
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Some(Box::new(turn)),
                        ));
                    };
                    if started.complete.is_some()
                        || started.provider_call_id != provider_call_id
                        || started.name != name
                    {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Some(Box::new(turn)),
                        ));
                    }
                    if !started.argument_fragments.is_empty() {
                        let Ok(fragment_arguments) =
                            serde_json::from_str::<serde_json::Value>(&started.argument_fragments)
                        else {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Some(Box::new(turn)),
                            ));
                        };
                        if fragment_arguments != arguments {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Some(Box::new(turn)),
                            ));
                        }
                    }
                    let call = match ToolCall::new(ToolCallId::new(), name, arguments)
                        .map(|call| call.with_provider_call_id(provider_call_id))
                    {
                        Ok(call) => call,
                        Err(_invalid_name) => {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Some(Box::new(turn)),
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
                        Some(Box::new(turn)),
                    ));
                }
                Some(Err(error)) => {
                    tracing::warn!(
                        failure_class = provider_error_class(&error),
                        provider_error = %error,
                        "provider stream failed"
                    );
                    return Err((RuntimeError::Provider(error), Some(Box::new(turn))));
                }
                Some(Ok(_)) => {
                    return Err((
                        RuntimeError::Provider(ProviderError::UnsupportedCapability),
                        Some(Box::new(turn)),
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
                        Some(Box::new(turn)),
                    ));
                };
                if started.not_requested {
                    turn.unrequested_tool_calls.push(call.id());
                }
                turn.tool_calls.push(call);
            }
            Ok(turn)
        } else {
            Err((
                RuntimeError::Provider(ProviderError::Protocol),
                Some(Box::new(turn)),
            ))
        }
    }
}
