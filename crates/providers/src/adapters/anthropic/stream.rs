use super::{MAX_DIAGNOSTIC_EVENT_TYPES, safe_anthropic_error_type};
use crate::{
    AnthropicToolIdShape, AnthropicToolIndexShape, AnthropicToolNameMatch,
    AnthropicToolUseStartDiagnostic, ProviderError, ProviderErrorClass, ProviderEvent,
    ProviderProtocolDiagnostic, ProviderRateLimitWindow,
};
use hull_core::{ProviderCallId, TokenUsage};
use reqwest::Response;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};
use tokio_util::sync::CancellationToken;

struct ActiveTool {
    id: ProviderCallId,
    name: String,
    arguments: String,
}

pub(super) struct AnthropicStreamState {
    events: crate::adapters::shared::SseResponseStream,
    cancellation: CancellationToken,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    tools: BTreeMap<u32, ActiveTool>,
    ignored_blocks: HashSet<u32>,
    tool_names: BTreeMap<String, String>,
    event_types: Vec<&'static str>,
    stop_reason: Option<&'static str>,
    stop_seen: bool,
    http_status: u16,
    max_output_tokens: u32,
    error_type: Option<&'static str>,
    usage: TokenUsage,
    done: bool,
    anthropic_tool_use_start: Option<AnthropicToolUseStartDiagnostic>,
}

impl AnthropicStreamState {
    pub(super) fn new(
        response: Response,
        cancellation: CancellationToken,
        tool_names: BTreeMap<String, String>,
        http_status: u16,
        rate_limits: Vec<ProviderRateLimitWindow>,
        max_output_tokens: u32,
    ) -> Self {
        let pending = rate_limits
            .into_iter()
            .map(|window| Ok(ProviderEvent::RateLimitWindow(window)))
            .collect();
        Self {
            events: crate::adapters::shared::SseResponseStream::new(response, cancellation.clone()),
            cancellation,
            pending,
            tools: BTreeMap::new(),
            ignored_blocks: HashSet::new(),
            tool_names,
            event_types: Vec::with_capacity(MAX_DIAGNOSTIC_EVENT_TYPES),
            max_output_tokens,
            stop_reason: None,
            stop_seen: false,
            http_status,
            error_type: None,
            usage: TokenUsage::default(),
            done: false,
            anthropic_tool_use_start: None,
        }
    }

    pub(super) async fn next_event(
        mut self,
    ) -> Option<(Result<ProviderEvent, ProviderError>, Self)> {
        loop {
            if self.done && self.pending.is_empty() {
                return None;
            }
            if self.cancellation.is_cancelled() {
                self.done = true;
                self.pending.clear();
                return Some((Err(ProviderError::Cancelled), self));
            }
            if let Some(event) = self.pending.pop_front() {
                return Some((event, self));
            }
            if self.done {
                return None;
            }

            match self.events.next_data().await {
                Ok(Some(event)) => {
                    if let Err(error) = self.consume_event(&event) {
                        self.done = true;
                        self.pending.push_back(Err(error));
                    }
                }
                Ok(None) => {
                    self.done = true;
                    if !self.stop_seen || !self.tools.is_empty() {
                        self.pending.push_back(Err(ProviderError::Protocol));
                    }
                }
                Err(error) => {
                    self.done = true;
                    self.pending.push_back(Err(error));
                }
            }
        }
    }

    fn consume_event(&mut self, data: &str) -> Result<(), ProviderError> {
        self.anthropic_tool_use_start = None;
        let event: Value = if let Ok(event) = serde_json::from_str(data) {
            event
        } else {
            self.record_event_type("other");
            return Err(self.protocol_diagnostic("other", None, None));
        };
        let Some(event_type) = event.get("type").and_then(Value::as_str) else {
            self.record_event_type("other");
            return Err(self.protocol_diagnostic("other", None, None));
        };
        if event_type == "message_stop" && self.stop_seen {
            return Ok(());
        }
        let safe_type = safe_event_type(event_type);
        self.record_event_type(safe_type);
        if event_type == "message_stop" {
            self.stop_seen = true;
        }
        if event_type == "message_delta"
            && let Some(stop_reason) = event.pointer("/delta/stop_reason").and_then(Value::as_str)
        {
            self.stop_reason = Some(safe_stop_reason(stop_reason));
        }
        if event_type == "content_block_start"
            && event.pointer("/content_block/type").and_then(Value::as_str) == Some("tool_use")
        {
            let id = event.pointer("/content_block/id");
            let name = event.pointer("/content_block/name");
            self.anthropic_tool_use_start = Some(AnthropicToolUseStartDiagnostic {
                index: if event_index(&event).is_ok() {
                    AnthropicToolIndexShape::Valid
                } else {
                    AnthropicToolIndexShape::Invalid
                },
                id: match id {
                    None => AnthropicToolIdShape::Missing,
                    Some(value) => match value.as_str() {
                        None => AnthropicToolIdShape::NotString,
                        Some("") => AnthropicToolIdShape::Empty,
                        Some(_) => AnthropicToolIdShape::NonEmpty,
                    },
                },
                name: match name {
                    None => AnthropicToolNameMatch::Missing,
                    Some(value) => match value.as_str() {
                        None => AnthropicToolNameMatch::NotString,
                        Some(name) if self.tool_names.contains_key(name) => {
                            AnthropicToolNameMatch::Requested
                        }
                        Some(_) => AnthropicToolNameMatch::NotRequested,
                    },
                },
            });
        }
        let result = self.consume_typed_event(event_type, &event);
        result.map_err(|error| match error {
            ProviderError::Caused {
                class: ProviderErrorClass::Protocol,
                source,
            } => self
                .protocol_diagnostic(
                    safe_type,
                    event
                        .pointer("/content_block/type")
                        .and_then(Value::as_str)
                        .map(safe_block_type),
                    event
                        .pointer("/delta/type")
                        .and_then(Value::as_str)
                        .map(safe_delta_type),
                )
                .with_protocol_diagnostic_source(*source),
            ProviderError::Protocol | ProviderError::ProtocolDiagnostic { .. } => self
                .protocol_diagnostic(
                    safe_type,
                    event
                        .pointer("/content_block/type")
                        .and_then(Value::as_str)
                        .map(safe_block_type),
                    event
                        .pointer("/delta/type")
                        .and_then(Value::as_str)
                        .map(safe_delta_type),
                ),
            other => other,
        })
    }

    fn record_event_type(&mut self, event_type: &'static str) {
        if self.event_types.len() < MAX_DIAGNOSTIC_EVENT_TYPES {
            self.event_types.push(event_type);
        }
    }

    fn protocol_diagnostic(
        &self,
        event_type: &'static str,
        block_type: Option<&'static str>,
        delta_type: Option<&'static str>,
    ) -> ProviderError {
        ProviderError::ProtocolDiagnostic {
            diagnostic: Box::new(ProviderProtocolDiagnostic {
                http_status: Some(self.http_status),
                error_type: self.error_type,
                event_type,
                block_type,
                delta_type,
                event_types: self.event_types.clone().into_boxed_slice(),
                open_tool_blocks: self.tools.len(),
                stop_reason: self.stop_reason,
                stop_seen: self.stop_seen,
                anthropic_tool_use_start: self.anthropic_tool_use_start,
            }),
            source: None,
        }
    }

    fn consume_typed_event(
        &mut self,
        event_type: &str,
        event: &Value,
    ) -> Result<(), ProviderError> {
        match event_type {
            "message_start" => self.start_message(event)?,
            "content_block_start" => self.start_content_block(event)?,
            "content_block_delta" => self.content_block_delta(event)?,
            "content_block_stop" => self.stop_content_block(event)?,
            "message_delta" => {
                if let Some(input) = event.pointer("/usage/input_tokens").and_then(Value::as_u64) {
                    self.usage.input = input;
                }
                if let Some(output) = event
                    .pointer("/usage/output_tokens")
                    .and_then(Value::as_u64)
                {
                    self.usage.output = output;
                }
                if let Some(cache_read) = event
                    .pointer("/usage/cache_read_input_tokens")
                    .and_then(Value::as_u64)
                {
                    self.usage.cache_read = Some(cache_read);
                }
                if let Some(cache_write) = event
                    .pointer("/usage/cache_creation_input_tokens")
                    .and_then(Value::as_u64)
                {
                    self.usage.cache_write = Some(cache_write);
                }
                if let Some(details) = event
                    .pointer("/usage")
                    .and_then(anthropic_cache_write_details)
                {
                    self.usage.cache_write_details = Some(details);
                }
            }
            "message_stop" => {
                self.stop_seen = true;
                if self.stop_reason == Some("max_tokens") {
                    self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
                    return Err(ProviderError::MaxTokens {
                        max_output_tokens: self.max_output_tokens,
                    });
                }
                let completed_tools = self
                    .tools
                    .iter()
                    .map(|(index, tool)| {
                        let arguments = if tool.arguments.trim().is_empty() {
                            Ok(json!({}))
                        } else {
                            serde_json::from_str(&tool.arguments)
                        }
                        .map_err(|source| {
                            ProviderError::with_source(ProviderErrorClass::Protocol, source)
                        })?;
                        Ok((*index, tool.id.clone(), tool.name.clone(), arguments))
                    })
                    .collect::<Result<Vec<_>, ProviderError>>()?;
                self.tools.clear();
                for (index, provider_call_id, name, arguments) in completed_tools {
                    self.pending.push_back(Ok(ProviderEvent::ToolCallComplete {
                        index,
                        provider_call_id,
                        name,
                        arguments,
                    }));
                }
                self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
                self.pending.push_back(Ok(ProviderEvent::Completed));
            }
            "error" => {
                let error_type = event
                    .pointer("/error/type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.error_type = Some(safe_anthropic_error_type(error_type));
                return Err(match error_type {
                    "authentication_error" | "permission_error" => ProviderError::Authentication,
                    "rate_limit_error" => ProviderError::RateLimited { retry_after: None },
                    "overloaded_error" | "api_error" => ProviderError::Transient,
                    "invalid_request_error" => ProviderError::InvalidRequest,
                    _ => ProviderError::Protocol,
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn start_message(&mut self, event: &Value) -> Result<(), ProviderError> {
        let usage = event
            .pointer("/message/usage")
            .ok_or(ProviderError::Protocol)?;
        self.usage.input = number(usage, "input_tokens")?;
        self.usage.cache_read = usage.get("cache_read_input_tokens").and_then(Value::as_u64);
        self.usage.cache_write = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64);
        self.usage.cache_write_details = anthropic_cache_write_details(usage);
        Ok(())
    }

    fn start_content_block(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = event_index(event)?;
        let block = event.get("content_block").ok_or(ProviderError::Protocol)?;
        let block_type = block
            .get("type")
            .and_then(Value::as_str)
            .ok_or(ProviderError::Protocol)?;
        if block_type == "tool_use" {
            let id = block
                .get("id")
                .and_then(Value::as_str)
                .ok_or(ProviderError::Protocol)?;
            let wire_name = block
                .get("name")
                .and_then(Value::as_str)
                .ok_or(ProviderError::Protocol)?;
            if wire_name.trim().is_empty() {
                return Err(ProviderError::Protocol);
            }
            let requested_name = self.tool_names.get(wire_name);
            let name = requested_name
                .cloned()
                .unwrap_or_else(|| wire_name.to_owned());
            let id = ProviderCallId::new(id).map_err(|source| {
                ProviderError::with_source(ProviderErrorClass::Protocol, source)
            })?;
            self.tools.insert(
                index,
                ActiveTool {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: String::new(),
                },
            );
            self.pending.push_back(Ok(ProviderEvent::ToolCallStarted {
                index,
                provider_call_id: id,
                name: name.clone(),
            }));
            if requested_name.is_none() {
                self.pending
                    .push_back(Ok(ProviderEvent::ToolCallNotRequested { index }));
            }
        } else if block_type != "text" {
            self.ignored_blocks.insert(index);
        }
        Ok(())
    }

    fn content_block_delta(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = event_index(event)?;
        if self.ignored_blocks.contains(&index) {
            return Ok(());
        }
        let delta = event.get("delta").ok_or(ProviderError::Protocol)?;
        match delta.get("type").and_then(Value::as_str) {
            Some("text_delta") => self.pending.push_back(Ok(ProviderEvent::TextDelta(
                delta
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(ProviderError::Protocol)?
                    .to_owned(),
            ))),
            Some("input_json_delta") => {
                let fragment = delta
                    .get("partial_json")
                    .and_then(Value::as_str)
                    .ok_or(ProviderError::Protocol)?;
                let tool = self.tools.get_mut(&index).ok_or(ProviderError::Protocol)?;
                tool.arguments.push_str(fragment);
                self.pending
                    .push_back(Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index,
                        fragment: fragment.to_owned(),
                    }));
            }
            _ => {}
        }
        Ok(())
    }

    fn stop_content_block(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = event_index(event)?;
        if self.ignored_blocks.remove(&index) {
            return Ok(());
        }
        if let Some(tool) = self.tools.get(&index) {
            let arguments = if tool.arguments.is_empty() {
                Ok(json!({}))
            } else {
                serde_json::from_str(&tool.arguments)
            };
            // Anthropic reports the stop reason after content_block_stop. Keep
            // incomplete tool JSON until then so max_tokens is not masked by a
            // premature protocol error.
            let Ok(arguments) = arguments else {
                return Ok(());
            };
            let Some(tool) = self.tools.remove(&index) else {
                return Ok(());
            };
            self.pending.push_back(Ok(ProviderEvent::ToolCallComplete {
                index,
                provider_call_id: tool.id,
                name: tool.name,
                arguments,
            }));
        }
        Ok(())
    }
}

fn safe_event_type(value: &str) -> &'static str {
    match value {
        "message_start" => "message_start",
        "content_block_start" => "content_block_start",
        "content_block_delta" => "content_block_delta",
        "content_block_stop" => "content_block_stop",
        "message_delta" => "message_delta",
        "message_stop" => "message_stop",
        "error" => "error",
        "ping" => "ping",
        _ => "other",
    }
}

fn safe_block_type(value: &str) -> &'static str {
    match value {
        "text" => "text",
        "tool_use" => "tool_use",
        "server_tool_use" => "server_tool_use",
        "thinking" => "thinking",
        "redacted_thinking" => "redacted_thinking",
        "web_search_tool_result" => "web_search_tool_result",
        "bash_code_execution_tool_result" => "bash_code_execution_tool_result",
        "text_editor_code_execution_tool_result" => "text_editor_code_execution_tool_result",
        _ => "other",
    }
}

fn safe_delta_type(value: &str) -> &'static str {
    match value {
        "text_delta" => "text_delta",
        "input_json_delta" => "input_json_delta",
        "thinking_delta" => "thinking_delta",
        "signature_delta" => "signature_delta",
        "citations_delta" => "citations_delta",
        "text_signature" => "text_signature",
        _ => "other",
    }
}

fn safe_stop_reason(value: &str) -> &'static str {
    match value {
        "end_turn" => "end_turn",
        "max_tokens" => "max_tokens",
        "stop_sequence" => "stop_sequence",
        "tool_use" => "tool_use",
        "pause_turn" => "pause_turn",
        "refusal" => "refusal",
        "model_context_window_exceeded" => "model_context_window_exceeded",
        _ => "other",
    }
}

fn anthropic_cache_write_details(usage: &Value) -> Option<hull_core::CacheWriteDetails> {
    let cache_creation = usage.get("cache_creation")?;
    Some(hull_core::CacheWriteDetails::Anthropic {
        cache_write_5m: cache_creation
            .get("ephemeral_5m_input_tokens")
            .and_then(Value::as_u64),
        cache_write_1h: cache_creation
            .get("ephemeral_1h_input_tokens")
            .and_then(Value::as_u64),
    })
}

fn event_index(event: &Value) -> Result<u32, ProviderError> {
    event
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or(ProviderError::Protocol)
}

fn number(value: &Value, key: &str) -> Result<u64, ProviderError> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(ProviderError::Protocol)
}
