//! The one fake provider: replays scripted turns and records every request it receives.

use crate::{
    ModelListCompleteness, Provider, ProviderEffort, ProviderError, ProviderEvent, ProviderFuture,
    ProviderModelList, ProviderRequest, ProviderSearchResult, ProviderStream, Route, RouteId,
};
use futures_util::{StreamExt, stream};
use hull_core::{
    ContentBlock, ContentHash, Message, ProviderCallId, TokenUsage, ToolCall, ToolCallId,
    ToolOutcome, ToolResult, ToolSchema,
};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
/// The events one `stream` call yields.
pub type Turn = Vec<Result<ProviderEvent, ProviderError>>;

/// A continuation whose original tool catalog had a wire-name collision.
#[must_use]
pub fn wire_name_replay_fixture() -> (String, ToolCall, ToolResult, ToolSchema) {
    let schema = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: serde_json::json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let first_catalog = [schema("a.b"), schema("a__b")];
    let original_wire_name = crate::adapters::shared::WireToolNames::new(&first_catalog)
        .expect("fixture names are distinct")
        .wire("a.b");
    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "a.b", serde_json::json!({}))
        .expect("fixture call is valid")
        .with_provider_call_id(ProviderCallId::new("call-1").expect("fixture provider ID is valid"))
        .with_provider_wire_name(original_wire_name.clone());
    let result = ToolResult::new(
        call_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "done".into(),
            }],
        },
    );
    (original_wire_name, call, result, schema("a.b"))
}

/// A turn that answers with `text`.
#[must_use]
pub fn text_turn(text: &str) -> Turn {
    vec![
        Ok(ProviderEvent::TextDelta(text.to_owned())),
        Ok(ProviderEvent::Completed),
    ]
}

/// A turn that proposes one tool call.
#[must_use]
pub fn tool_turn(call_id: &str, name: &str, arguments: serde_json::Value) -> Turn {
    tool_calls_turn(&[(call_id, name, arguments)])
}

/// A turn that proposes several tool calls, as `(call id, name, arguments)`.
#[must_use]
pub fn tool_calls_turn(calls: &[(&str, &str, serde_json::Value)]) -> Turn {
    let mut events = Vec::new();
    for (index, (call_id, name, arguments)) in (0..).zip(calls) {
        let Ok(provider_call_id) = ProviderCallId::new(*call_id) else {
            return vec![Err(ProviderError::InvalidRequest)];
        };
        events.extend([
            Ok(ProviderEvent::ToolCallStarted {
                index,
                provider_call_id: provider_call_id.clone(),
                name: (*name).to_owned(),
            }),
            Ok(ProviderEvent::ToolCallArgumentsDelta {
                index,
                fragment: arguments.to_string(),
            }),
            Ok(ProviderEvent::ToolCallComplete {
                index,
                provider_call_id,
                name: (*name).to_owned(),
                wire_name: (*name).to_owned(),
                arguments: arguments.clone(),
            }),
        ]);
    }
    events.push(Ok(ProviderEvent::Completed));
    events
}

/// Inserts token usage before the turn's final event.
#[must_use]
pub fn with_usage(mut turn: Turn, input: u64, output: u64) -> Turn {
    let usage = TokenUsage {
        input,
        output,
        cache_read: Some(0),
        cache_write: Some(0),
        cache_write_details: None,
    };
    turn.insert(
        turn.len().saturating_sub(1),
        Ok(ProviderEvent::Usage(usage)),
    );
    turn
}

/// What a provider was asked to generate.
pub struct RecordedRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSchema>,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

struct Gate {
    started: Arc<Notify>,
    release: Arc<Notify>,
    dropped: Option<Arc<Notify>>,
    call_number: Option<usize>,
    before_turn: bool,
}

type TurnResponder = dyn Fn(usize, &[Message]) -> Turn + Send + Sync;

struct StreamDropSignal(Arc<Notify>);

impl Drop for StreamDropSignal {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

/// Replays scripted turns or builds each response from the current request.
pub struct ScriptedProvider {
    turns: Vec<Turn>,
    responder: Option<Box<TurnResponder>>,
    input_tokens: Option<u32>,
    gate: Option<Gate>,
    requests: Mutex<Vec<RecordedRequest>>,
    native_results: Option<Result<Vec<ProviderSearchResult>, ProviderError>>,
    model_list: Result<ProviderModelList, ProviderError>,
    native_requests: Mutex<Vec<(RouteId, String)>>,
}

impl ScriptedProvider {
    #[must_use]
    pub fn new(turns: Vec<Turn>) -> Self {
        Self {
            turns,
            responder: None,
            input_tokens: None,
            gate: None,
            requests: Mutex::new(Vec::new()),
            native_results: None,
            model_list: Ok(ProviderModelList {
                models: vec![crate::ProviderModel {
                    supported_efforts: Vec::new(),
                    id: "scripted-model".to_owned(),
                    display_name: None,
                    context_window_tokens: None,
                    max_output_tokens: None,
                    pricing: None,
                }],
                completeness: ModelListCompleteness::Complete,
                source_host: None,
                http_status: None,
            }),
            native_requests: Mutex::new(Vec::new()),
        }
    }

    /// Answers `count_input_tokens` with a fixed count instead of failing closed.
    #[must_use]
    pub const fn with_input_tokens(mut self, tokens: u32) -> Self {
        self.input_tokens = Some(tokens);
        self
    }

    /// Builds each turn from the current messages and zero-based stream call number.
    #[must_use]
    pub fn with_responder(
        mut self,
        responder: impl Fn(usize, &[Message]) -> Turn + Send + Sync + 'static,
    ) -> Self {
        self.responder = Some(Box::new(responder));
        self
    }

    /// Notifies `started` when the stream reaches its held final event, then waits for `release`.
    #[must_use]
    pub fn with_gate(mut self, started: Arc<Notify>, release: Arc<Notify>) -> Self {
        self.gate = Some(Gate {
            started,
            release,
            dropped: None,
            call_number: None,
            before_turn: false,
        });
        self
    }

    /// Pauses before yielding one zero-based stream call, then awaits `release`.
    #[must_use]
    pub fn with_gate_at_call(
        mut self,
        call_number: usize,
        started: Arc<Notify>,
        release: Arc<Notify>,
    ) -> Self {
        self.gate = Some(Gate {
            started,
            release,
            dropped: None,
            call_number: Some(call_number),
            before_turn: true,
        });
        self
    }

    /// Notifies when the gated final-event future is dropped, including on cancellation.
    #[must_use]
    pub fn with_gate_drop_observation(mut self, dropped: Arc<Notify>) -> Self {
        if let Some(gate) = &mut self.gate {
            gate.dropped = Some(dropped);
        }
        self
    }

    /// Enables native search with fixed, local results.
    #[must_use]
    pub fn with_native_search(mut self, results: Vec<ProviderSearchResult>) -> Self {
        self.native_results = Some(Ok(results));
        self
    }

    /// Enables native search that always fails with `error`.
    #[must_use]
    pub fn with_native_search_error(mut self, error: ProviderError) -> Self {
        self.native_results = Some(Err(error));
        self
    }

    /// Returns a fixed synthetic model list with explicit completeness.
    #[must_use]
    pub fn with_model_list(
        mut self,
        model_ids: Vec<String>,
        completeness: ModelListCompleteness,
    ) -> Self {
        self.model_list = Ok(ProviderModelList {
            models: model_ids
                .into_iter()
                .map(|id| crate::ProviderModel {
                    supported_efforts: Vec::new(),
                    id,
                    display_name: None,
                    context_window_tokens: None,
                    max_output_tokens: None,
                    pricing: None,
                })
                .collect(),
            completeness,
            source_host: None,
            http_status: None,
        });
        self
    }

    /// Returns a fixed synthetic model-discovery failure.
    #[must_use]
    pub fn with_model_list_error(mut self, error: ProviderError) -> Self {
        self.model_list = Err(error);
        self
    }

    /// Reads the route and query for each native-search request.
    pub fn native_requests<T>(&self, read: impl FnOnce(&[(RouteId, String)]) -> T) -> T {
        read(
            &self
                .native_requests
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Reads the requests received so far, oldest first.
    pub fn requests<T>(&self, read: impl FnOnce(&[RecordedRequest]) -> T) -> T {
        read(&self.requests.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn request_count(&self) -> usize {
        self.requests(<[RecordedRequest]>::len)
    }
}

impl Provider for ScriptedProvider {
    fn native_web_search_provider(&self, _route: &Route) -> Option<&'static str> {
        self.native_results.as_ref().map(|_| "scripted-native")
    }

    fn native_web_search(
        &self,
        route: &Route,
        query: &str,
        _max_results: usize,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<Vec<ProviderSearchResult>, ProviderError>> {
        self.native_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((route.id.clone(), query.to_owned()));
        let results = self.native_results.clone();
        Box::pin(async move { results.unwrap_or(Err(ProviderError::UnsupportedCapability)) })
    }

    fn list_models(
        &self,
        _route: &crate::Route,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderModelList, ProviderError>> {
        let result = self.model_list.clone();
        Box::pin(async move { result })
    }

    fn count_input_tokens(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let tokens = self.input_tokens;
        Box::pin(async move { tokens.ok_or(ProviderError::UnsupportedCapability) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let call_number = requests.len();
        let turn_index = call_number.min(self.turns.len().saturating_sub(1));
        requests.push(RecordedRequest {
            messages: request.messages().to_vec(),
            tools: request.tools().to_vec(),
            effort: request.effort(),
            max_output_tokens: request.max_output_tokens(),
        });
        drop(requests);
        let mut events = self.responder.as_ref().map_or_else(
            || self.turns.get(turn_index).cloned().unwrap_or_default(),
            |responder| responder(call_number, request.messages()),
        );
        let gate = self
            .gate
            .as_ref()
            .filter(|gate| gate.call_number.is_none_or(|gated| gated == call_number))
            .map(|gate| {
                (
                    gate.started.clone(),
                    gate.release.clone(),
                    gate.dropped.clone(),
                    gate.before_turn,
                )
            });
        Box::pin(async move {
            let Some((started, release, dropped, before_turn)) = gate else {
                return Ok(Box::pin(stream::iter(events)) as ProviderStream);
            };
            if before_turn {
                let pause = stream::once(async move {
                    let _drop_signal = dropped.map(StreamDropSignal);
                    started.notify_one();
                    release.notified().await;
                    None::<Result<ProviderEvent, ProviderError>>
                })
                .filter_map(|event| async move { event });
                return Ok(Box::pin(pause.chain(stream::iter(events))) as ProviderStream);
            }
            let last = events.pop();
            let held = stream::once(async move {
                let _drop_signal = dropped.map(StreamDropSignal);
                started.notify_one();
                release.notified().await;
                last
            })
            .filter_map(|event| async move { event });
            Ok(Box::pin(stream::iter(events).chain(held)) as ProviderStream)
        })
    }
}
