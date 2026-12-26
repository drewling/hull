use crate::adapters::Secret;
use crate::adapters::shared::{self, WireToolNames};
use crate::{FailureKind, ProviderError, ProviderEvent};
use hull_core::{ProviderCallId, TokenUsage};
use reqwest::Response;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use tokio_util::sync::CancellationToken;

pub(super) async fn codex_search_response(
    response: Response,
    cancellation: CancellationToken,
) -> Result<Value, ProviderError> {
    let mut events = crate::adapters::shared::SseResponseStream::new(response, cancellation);
    let mut output_items = BTreeMap::new();
    let mut output_bytes = 0_usize;
    loop {
        let data = events.next_data().await?.ok_or(ProviderError::Protocol)?;
        if data.len() > crate::adapters::shared::MAX_PROVIDER_RESPONSE_BYTES {
            return Err(ProviderError::Protocol);
        }
        let event: Value = serde_json::from_str(&data).map_err(|_| ProviderError::Protocol)?;
        match event.get("type").and_then(Value::as_str) {
            Some("response.completed") => {
                let mut response = event
                    .get("response")
                    .cloned()
                    .ok_or(ProviderError::Protocol)?;
                if response
                    .get("output")
                    .and_then(Value::as_array)
                    .is_some_and(|output| !output.is_empty())
                {
                    return Ok(response);
                }
                if !output_items.is_empty() {
                    let output = output_items.into_values().map(|(item, _)| item).collect();
                    response
                        .as_object_mut()
                        .ok_or(ProviderError::Protocol)?
                        .insert("output".into(), Value::Array(output));
                }
                return Ok(response);
            }
            Some("response.failed" | "response.incomplete" | "error") => {
                return Err(ProviderError::Protocol);
            }
            Some("response.output_item.done") => {
                let index = event
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .ok_or(ProviderError::Protocol)?;
                let item = event.get("item").cloned().ok_or(ProviderError::Protocol)?;
                let item_bytes = data.len();
                if let Some((_, prior_bytes)) = output_items.insert(index, (item, item_bytes)) {
                    output_bytes = output_bytes.saturating_sub(prior_bytes);
                }
                output_bytes = output_bytes.saturating_add(item_bytes);
                if output_bytes > crate::adapters::shared::MAX_PROVIDER_RESPONSE_BYTES {
                    return Err(ProviderError::Protocol);
                }
            }
            _ => {}
        }
    }
}

pub(super) enum Events {
    Http(Box<crate::adapters::shared::SseResponseStream>),
    Socket(Box<super::socket::SocketEvents>),
}

impl Events {
    async fn next_data(&mut self) -> Result<Option<String>, ProviderError> {
        match self {
            Self::Http(events) => events.next_data().await,
            Self::Socket(events) => events.next_data().await,
        }
    }
}

/// Which message item and content part the reply's text is in. A new one starts a paragraph.
#[derive(Default)]
pub(super) struct TextPart(Option<[Option<u64>; 2]>);

impl TextPart {
    pub(super) fn starts_paragraph(&mut self, delta: &Value) -> bool {
        if delta["delta"].as_str().is_none_or(str::is_empty) {
            return false;
        }
        let part = [&delta["output_index"], &delta["content_index"]].map(Value::as_u64);
        self.0
            .replace(part)
            .is_some_and(|previous| previous != part)
    }
}

struct ActiveTool {
    call_id: ProviderCallId,
    name: String,
    wire_name: String,
    arguments: String,
}

pub(super) struct OpenAiStreamState {
    events: Events,
    http_status: u16,
    /// The request credential, so an error event that echoes it is dropped.
    secret: Secret,
    cancellation: CancellationToken,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    tools: BTreeMap<u32, ActiveTool>,
    tool_names: WireToolNames,
    seen_call_ids: BTreeSet<ProviderCallId>,
    usage: TokenUsage,
    done: bool,
    completed: bool,
    activity_seen: bool,
    /// A reasoning summary part has started, so the next one needs a paragraph break.
    summary_started: bool,
    text_part: TextPart,
}

impl OpenAiStreamState {
    pub(super) fn new(
        events: Events,
        http_status: u16,
        cancellation: CancellationToken,
        tool_names: WireToolNames,
        secret: Secret,
    ) -> Self {
        Self {
            events,
            http_status,
            secret,
            cancellation,
            pending: VecDeque::new(),
            tools: BTreeMap::new(),
            tool_names,
            seen_call_ids: BTreeSet::new(),
            usage: TokenUsage::default(),
            done: false,
            completed: false,
            activity_seen: false,
            summary_started: false,
            text_part: TextPart::default(),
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
                    if !self.completed || !self.tools.is_empty() {
                        self.log_protocol_error("stream_end");
                        self.pending.push_back(Err(if self.completed {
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
                    if matches!(
                        error,
                        ProviderError::Protocol
                            | ProviderError::Caused {
                                kind: FailureKind::Other,
                                ..
                            }
                    ) {
                        self.log_protocol_error("sse_framing");
                    }
                    self.pending.push_back(Err(error));
                }
            }
        }
    }

    fn consume_event(&mut self, data: &str) -> Result<(), ProviderError> {
        let event: Value = serde_json::from_str(data).map_err(|_| {
            self.log_protocol_error("other");
            ProviderError::MalformedResponse
        })?;
        let event_type = event.get("type").and_then(Value::as_str);

        let result = (|| {
            match event_type {
                Some("response.output_text.delta") => {
                    let delta = event
                        .get("delta")
                        .and_then(Value::as_str)
                        .ok_or(ProviderError::MalformedResponse)?;
                    if self.text_part.starts_paragraph(&event) {
                        self.pending
                            .push_back(Ok(ProviderEvent::TextDelta("\n\n".to_owned())));
                    }
                    self.pending
                        .push_back(Ok(ProviderEvent::TextDelta(delta.to_owned())));
                }
                Some("response.reasoning_summary_part.added") => {
                    if std::mem::replace(&mut self.summary_started, true) {
                        self.pending
                            .push_back(Ok(ProviderEvent::ReasoningSummaryDelta("\n\n".to_owned())));
                    }
                }
                Some("response.reasoning_summary_text.delta") => {
                    let delta = event
                        .get("delta")
                        .and_then(Value::as_str)
                        .ok_or(ProviderError::MalformedResponse)?;
                    self.summary_started = true;
                    self.pending
                        .push_back(Ok(ProviderEvent::ReasoningSummaryDelta(delta.to_owned())));
                }
                Some("response.output_item.added") => self.output_item_added(&event)?,
                Some("response.function_call_arguments.delta") => {
                    self.function_arguments_delta(&event)?;
                }
                Some("response.function_call_arguments.done") => {
                    self.function_arguments_done(&event)?;
                }
                Some("response.output_item.done") => self.output_item_done(&event)?,
                Some("response.completed" | "response.incomplete") => {
                    if event_type == Some("response.incomplete") {
                        self.tools.clear();
                    }
                    if self.completed {
                        return Err(ProviderError::MalformedResponse);
                    }
                    if !self.tools.is_empty() {
                        return Err(ProviderError::UnfinishedToolCall);
                    }
                    if let Some(usage) = event.pointer("/response/usage") {
                        self.usage.context_total =
                            usage.get("input_tokens").and_then(Value::as_u64);
                        self.usage.input = usage
                            .get("input_tokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        self.usage.output = usage
                            .get("output_tokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let input_details = usage.get("input_tokens_details");
                        self.usage.cache_read = input_details
                            .and_then(|details| details.get("cached_tokens"))
                            .and_then(Value::as_u64);
                        self.usage.cache_write = input_details
                            .and_then(|details| details.get("cache_write_tokens"))
                            .and_then(Value::as_u64);
                        self.usage.cache_write_details = input_details
                            .and_then(|details| details.get("cache_write_tokens_details"))
                            .map(|details| hull_core::CacheWriteDetails::OpenAi {
                                cache_write_30m: details
                                    .get("ttl_30m_tokens")
                                    .and_then(Value::as_u64),
                                cache_write_12h: details
                                    .get("ttl_12h_tokens")
                                    .and_then(Value::as_u64),
                            });
                    }
                    // OpenAI counts cached tokens inside `input_tokens`; report uncached input.
                    let cached = self
                        .usage
                        .cache_read
                        .unwrap_or_default()
                        .saturating_add(self.usage.cache_write.unwrap_or_default());
                    self.usage.input = self.usage.input.saturating_sub(cached);
                    self.completed = true;
                    self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
                    if event_type == Some("response.incomplete") {
                        let reason = event.pointer("/response/incomplete_details/reason");
                        self.pending.push_back(
                            if reason.and_then(Value::as_str) == Some("max_output_tokens") {
                                Err(ProviderError::MaxTokens {
                                    max_output_tokens: event
                                        .pointer("/response/max_output_tokens")
                                        .and_then(Value::as_u64)
                                        .and_then(|limit| u32::try_from(limit).ok())
                                        .unwrap_or_default(),
                                })
                            } else {
                                Ok(ProviderEvent::Incomplete)
                            },
                        );
                    } else {
                        self.pending.push_back(Ok(ProviderEvent::Completed));
                    }
                }
                Some("response.failed" | "error") => {
                    return Err(crate::adapters::shared::stream_error(
                        map_api_error(&event),
                        api_error_message(&event),
                        Some(self.secret.expose()),
                    ));
                }
                Some(_) => {}
                None => return Err(ProviderError::MalformedResponse),
            }
            Ok(())
        })();

        if matches!(
            result,
            Err(ProviderError::MalformedResponse
                | ProviderError::MalformedToolCall
                | ProviderError::Caused {
                    kind: FailureKind::Other,
                    ..
                })
        ) {
            self.log_protocol_error(event_type.unwrap_or("other"));
        }
        result
    }

    fn log_protocol_error(&self, event_type: &str) {
        tracing::debug!(
            event_type = safe_event_type(event_type),
            http_status = self.http_status,
            completed = self.completed,
            open_tool_blocks = self.tools.len(),
            "openai stream protocol error"
        );
    }

    fn output_item_added(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let Some(item) = event.get("item") else {
            return Err(ProviderError::MalformedResponse);
        };
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            return Ok(());
        }
        let call_id = item
            .get("call_id")
            .and_then(Value::as_str)
            .ok_or(ProviderError::MalformedToolCall)?;
        let call_id = ProviderCallId::new(call_id).map_err(|_| ProviderError::MalformedToolCall)?;
        let wire_name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or(ProviderError::MalformedToolCall)?;
        let name = self
            .tool_names
            .get(wire_name)
            .ok_or(ProviderError::MalformedToolCall)?
            .clone();
        if self.tools.contains_key(&index) || !self.seen_call_ids.insert(call_id.clone()) {
            return Err(ProviderError::MalformedToolCall);
        }
        self.pending.push_back(Ok(ProviderEvent::ToolCallStarted {
            index,
            provider_call_id: call_id.clone(),
            name: name.clone(),
        }));
        self.tools.insert(
            index,
            ActiveTool {
                call_id,
                name,
                wire_name: wire_name.to_owned(),
                arguments: String::new(),
            },
        );
        Ok(())
    }

    fn function_arguments_delta(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let delta = event
            .get("delta")
            .and_then(Value::as_str)
            .ok_or(ProviderError::MalformedToolCall)?;
        let tool = self
            .tools
            .get_mut(&index)
            .ok_or(ProviderError::MalformedToolCall)?;
        tool.arguments.push_str(delta);
        self.pending
            .push_back(Ok(ProviderEvent::ToolCallArgumentsDelta {
                index,
                fragment: delta.to_owned(),
            }));
        Ok(())
    }

    fn function_arguments_done(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let arguments = event
            .get("arguments")
            .and_then(Value::as_str)
            .ok_or(ProviderError::MalformedToolCall)?;
        let tool = self
            .tools
            .get_mut(&index)
            .ok_or(ProviderError::MalformedToolCall)?;
        if !tool.arguments.is_empty() && tool.arguments != arguments {
            return Err(ProviderError::MalformedToolCall);
        }
        arguments.clone_into(&mut tool.arguments);
        Ok(())
    }

    fn output_item_done(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let Some(item) = event.get("item") else {
            return Err(ProviderError::MalformedResponse);
        };
        if item.get("type").and_then(Value::as_str) == Some("reasoning") {
            if item.get("encrypted_content").is_some() {
                self.pending
                    .push_back(Ok(ProviderEvent::ReasoningItem(item.clone())));
            }
            return Ok(());
        }
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            return Ok(());
        }
        if item.get("status").and_then(Value::as_str) == Some("incomplete") {
            // The terminal response supplies the stop reason. Keep this call unfinished.
            return Ok(());
        }
        let Some(tool) = self.tools.remove(&index) else {
            return Err(ProviderError::MalformedToolCall);
        };
        if item.get("call_id").and_then(Value::as_str) != Some(tool.call_id.as_str())
            || item.get("name").and_then(Value::as_str) != Some(tool.wire_name.as_str())
        {
            return Err(ProviderError::MalformedToolCall);
        }
        let arguments = if tool.arguments.is_empty() {
            let final_arguments = item
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if final_arguments.is_empty() {
                json!({})
            } else {
                serde_json::from_str(final_arguments)
                    .map_err(|_| ProviderError::MalformedToolCall)?
            }
        } else {
            serde_json::from_str(&tool.arguments).map_err(|_| ProviderError::MalformedToolCall)?
        };
        self.pending.push_back(Ok(ProviderEvent::ToolCallComplete {
            index,
            provider_call_id: tool.call_id,
            name: tool.name,
            wire_name: tool.wire_name,
            arguments,
        }));
        Ok(())
    }
}

fn safe_event_type(value: &str) -> &'static str {
    match value {
        "response.created" => "response.created",
        "response.in_progress" => "response.in_progress",
        "response.output_item.added" => "response.output_item.added",
        "response.output_item.done" => "response.output_item.done",
        "response.output_text.delta" => "response.output_text.delta",
        "response.function_call_arguments.delta" => "response.function_call_arguments.delta",
        "response.function_call_arguments.done" => "response.function_call_arguments.done",
        "response.completed" => "response.completed",
        "response.incomplete" => "response.incomplete",
        "response.failed" => "response.failed",
        "error" => "error",
        "stream_end" => "stream_end",
        "sse_framing" => "sse_framing",
        _ => "other",
    }
}

fn output_index(event: &Value) -> Result<u32, ProviderError> {
    let value = event
        .get("output_index")
        .and_then(Value::as_u64)
        .ok_or(ProviderError::MalformedResponse)?;
    super::response_u32(value)
}

pub(super) fn map_api_error(event: &Value) -> ProviderError {
    let code = api_error_code(event).unwrap_or_default();
    match code {
        "rate_limit_exceeded" => ProviderError::RateLimited { retry_after: None },
        "server_error" | "service_unavailable" | "server_is_overloaded" | "slow_down" => {
            ProviderError::Transient
        }
        "invalid_api_key" | "authentication_error" => ProviderError::Authentication,
        "context_length_exceeded" => ProviderError::ContextWindowExceeded,
        "invalid_request_error" => ProviderError::InvalidRequest,
        _ => match api_error_type(event) {
            Some("rate_limit_exceeded") => ProviderError::RateLimited { retry_after: None },
            Some("server_error" | "service_unavailable" | "overloaded_error") => {
                ProviderError::Transient
            }
            Some("invalid_api_key" | "authentication_error") => ProviderError::Authentication,
            Some("invalid_request_error") => ProviderError::InvalidRequest,
            _ => ProviderError::Protocol,
        },
    }
}

fn api_error_code(event: &Value) -> Option<&str> {
    event
        .pointer("/response/error/code")
        .or_else(|| event.pointer("/error/code"))
        .or_else(|| {
            (event.get("type").and_then(Value::as_str) == Some("error"))
                .then(|| event.get("code"))
                .flatten()
        })
        .and_then(Value::as_str)
}

fn api_error_message(event: &Value) -> Option<&str> {
    event
        .pointer("/response/error/message")
        .or_else(|| event.pointer("/error/message"))
        .or_else(|| event.get("message"))
        .and_then(Value::as_str)
}

fn api_error_type(event: &Value) -> Option<&str> {
    event
        .pointer("/response/error/type")
        .or_else(|| event.pointer("/error/type"))
        .and_then(Value::as_str)
}
