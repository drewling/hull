use crate::adapters::Secret;
use crate::adapters::shared::{self, WireToolNames};
use crate::{FailureKind, ProviderError, ProviderEvent, ProviderRateLimitWindow};
use hull_core::{ProviderCallId, TokenUsage};
use reqwest::Response;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};
use tokio_util::sync::CancellationToken;

struct ActiveTool {
    id: ProviderCallId,
    name: String,
    wire_name: String,
    arguments: String,
}

pub(super) struct AnthropicStreamState {
    events: crate::adapters::shared::SseResponseStream,
    cancellation: CancellationToken,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    tools: BTreeMap<u32, ActiveTool>,
    ignored_blocks: HashSet<u32>,
    /// A thinking block has started, so the next one needs a paragraph break.
    thinking_started: bool,
    /// The content block the reply's text is in. A new one starts a paragraph; Hull's chat
    /// requests ask for no citations, which would split one sentence across blocks.
    text_block: Option<u32>,
    tool_names: WireToolNames,
    stop_error: Option<ProviderError>,
    stop_seen: bool,
    activity_seen: bool,
    http_status: u16,
    max_output_tokens: u32,
    /// The request credential, so an error event that echoes it is dropped.
    secret: Secret,
    usage: TokenUsage,
    done: bool,
}

impl AnthropicStreamState {
    pub(super) fn new(
        response: Response,
        cancellation: CancellationToken,
        tool_names: WireToolNames,
        http_status: u16,
        rate_limits: Vec<ProviderRateLimitWindow>,
        max_output_tokens: u32,
        secret: Secret,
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
            thinking_started: false,
            text_block: None,
            tool_names,
            max_output_tokens,
            stop_error: None,
            stop_seen: false,
            activity_seen: false,
            http_status,
            secret,
            usage: TokenUsage::default(),
            done: false,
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
                self.activity_seen |= shared::is_answer_activity(&event);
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
                        self.pending.push_back(Err(if self.stop_seen {
                            ProviderError::UnfinishedToolCall
                        } else {
                            shared::unfinished_stream_error(
                                !self.tools.is_empty(),
                                self.activity_seen,
                            )
                        }));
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
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return Err(self.protocol_error("other"));
        };
        let Some(event_type) = event.get("type").and_then(Value::as_str) else {
            return Err(self.protocol_error("other"));
        };
        if event_type == "message_stop" && self.stop_seen {
            return Ok(());
        }
        if event_type == "message_stop" {
            self.stop_seen = true;
        }
        if let Some(stop_reason) = event.pointer("/delta/stop_reason").and_then(Value::as_str)
            && event_type == "message_delta"
        {
            self.stop_error = match stop_reason {
                "max_tokens" => Some(ProviderError::MaxTokens {
                    max_output_tokens: self.max_output_tokens,
                }),
                "model_context_window_exceeded" => Some(ProviderError::ContextWindowExceeded),
                _ => None,
            };
        }
        let result = self.consume_typed_event(event_type, &event);
        if matches!(
            result,
            Err(ProviderError::Protocol
                | ProviderError::Caused {
                    kind: FailureKind::Other,
                    ..
                })
        ) {
            self.log_protocol_error(safe_event_type(event_type));
        }
        result
    }

    fn protocol_error(&self, event_type: &str) -> ProviderError {
        self.log_protocol_error(event_type);
        ProviderError::MalformedResponse
    }

    fn log_protocol_error(&self, event_type: &str) {
        tracing::debug!(
            event_type,
            http_status = self.http_status,
            stop_seen = self.stop_seen,
            open_tool_blocks = self.tools.len(),
            "anthropic stream protocol error"
        );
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
                self.usage.context_total = self
                    .usage
                    .cache_read
                    .zip(self.usage.cache_write)
                    .and_then(|(read, write)| {
                        self.usage.input.checked_add(read)?.checked_add(write)
                    });
                self.stop_seen = true;
                if let Some(error) = self.stop_error.take() {
                    self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
                    return Err(error);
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
                        .map_err(|_| ProviderError::MalformedToolCall)?;
                        Ok((
                            *index,
                            tool.id.clone(),
                            tool.name.clone(),
                            tool.wire_name.clone(),
                            arguments,
                        ))
                    })
                    .collect::<Result<Vec<_>, ProviderError>>()?;
                self.tools.clear();
                for (index, provider_call_id, name, wire_name, arguments) in completed_tools {
                    self.pending.push_back(Ok(ProviderEvent::ToolCallComplete {
                        index,
                        provider_call_id,
                        name,
                        wire_name,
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
                let category = match error_type {
                    "authentication_error" | "permission_error" => ProviderError::Authentication,
                    "rate_limit_error" => ProviderError::RateLimited { retry_after: None },
                    "overloaded_error" | "api_error" => ProviderError::Transient,
                    "invalid_request_error" if shared::is_context_limit(event) => {
                        ProviderError::ContextWindowExceeded
                    }
                    "invalid_request_error" => ProviderError::InvalidRequest,
                    _ => ProviderError::Protocol,
                };
                return Err(crate::adapters::shared::stream_error(
                    category,
                    event.pointer("/error/message").and_then(Value::as_str),
                    Some(self.secret.expose()),
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn start_message(&mut self, event: &Value) -> Result<(), ProviderError> {
        let usage = event
            .pointer("/message/usage")
            .ok_or(ProviderError::MalformedResponse)?;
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
        let block = event
            .get("content_block")
            .ok_or(ProviderError::MalformedResponse)?;
        let block_type = block
            .get("type")
            .and_then(Value::as_str)
            .ok_or(ProviderError::MalformedResponse)?;
        if block_type == "tool_use" {
            let id = block
                .get("id")
                .and_then(Value::as_str)
                .ok_or(ProviderError::MalformedResponse)?;
            let wire_name = block
                .get("name")
                .and_then(Value::as_str)
                .ok_or(ProviderError::MalformedResponse)?;
            if wire_name.trim().is_empty() {
                return Err(ProviderError::MalformedResponse);
            }
            let requested_name = self.tool_names.get(wire_name);
            let name = requested_name
                .cloned()
                .unwrap_or_else(|| wire_name.to_owned());
            let id = ProviderCallId::new(id).map_err(|_| ProviderError::MalformedToolCall)?;
            self.tools.insert(
                index,
                ActiveTool {
                    id: id.clone(),
                    name: name.clone(),
                    wire_name: wire_name.to_owned(),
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
        } else if block_type == "thinking" {
            if std::mem::replace(&mut self.thinking_started, true) {
                self.pending
                    .push_back(Ok(ProviderEvent::ReasoningSummaryDelta("\n\n".to_owned())));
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
        let delta = event.get("delta").ok_or(ProviderError::MalformedResponse)?;
        match delta.get("type").and_then(Value::as_str) {
            Some("text_delta") => {
                let text = delta
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(ProviderError::MalformedResponse)?;
                if !text.is_empty()
                    && self
                        .text_block
                        .replace(index)
                        .is_some_and(|previous| previous != index)
                {
                    self.pending
                        .push_back(Ok(ProviderEvent::TextDelta("\n\n".to_owned())));
                }
                self.pending
                    .push_back(Ok(ProviderEvent::TextDelta(text.to_owned())));
            }
            // The signature and any encrypted continuation data stay out of the display.
            Some("thinking_delta") => {
                if let Some(text) = delta
                    .get("thinking")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                {
                    self.pending
                        .push_back(Ok(ProviderEvent::ReasoningSummaryDelta(text.to_owned())));
                }
            }
            Some("input_json_delta") => {
                let fragment = delta
                    .get("partial_json")
                    .and_then(Value::as_str)
                    .ok_or(ProviderError::MalformedResponse)?;
                let tool = self
                    .tools
                    .get_mut(&index)
                    .ok_or(ProviderError::MalformedToolCall)?;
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
                wire_name: tool.wire_name,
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
        .ok_or(ProviderError::MalformedResponse)
}

fn number(value: &Value, key: &str) -> Result<u64, ProviderError> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(ProviderError::MalformedResponse)
}
