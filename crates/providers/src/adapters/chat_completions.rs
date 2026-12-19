//! OpenAI Chat Completions adapter. One wire format serves Ollama, LM Studio, OpenRouter,
//! Groq, DeepSeek, Together and Gemini's compatible endpoint; they differ only in route config.
//! Learn-only reference for the provider range: jcode.

use super::{
    CredentialSource,
    shared::{
        SseResponseStream, WireToolNames, checked_response, send_cancellable, tool_description,
        tool_parameters, tool_result_images, tool_result_text,
    },
};
use crate::{
    FailureKind, ImageLimits, Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId,
    ProviderRequest, ProviderStream,
};
use base64::Engine as _;
use hull_core::{ContentBlock, ProviderCallId, Role, TokenUsage};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// A named route starting point: the endpoint and the environment variable holding its key.
pub struct Preset {
    pub name: &'static str,
    pub base_url: &'static str,
    /// `None` for local servers that take no key.
    pub key_env: Option<&'static str>,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "ollama",
        base_url: "http://localhost:11434/v1",
        key_env: None,
    },
    Preset {
        name: "lmstudio",
        base_url: "http://localhost:1234/v1",
        key_env: None,
    },
    Preset {
        name: "openrouter",
        base_url: "https://openrouter.ai/api/v1",
        key_env: Some("OPENROUTER_API_KEY"),
    },
    Preset {
        name: "groq",
        base_url: "https://api.groq.com/openai/v1",
        key_env: Some("GROQ_API_KEY"),
    },
    Preset {
        name: "deepseek",
        base_url: "https://api.deepseek.com/v1",
        key_env: Some("DEEPSEEK_API_KEY"),
    },
    Preset {
        name: "together",
        base_url: "https://api.together.ai/v1",
        key_env: Some("TOGETHER_API_KEY"),
    },
    Preset {
        name: "gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        key_env: Some("GEMINI_API_KEY"),
    },
];

/// Chat Completions adapter. Client initialization failures surface as transient provider
/// errors when an operation is attempted.
pub struct ChatCompletionsAdapter {
    client: Result<Client, ProviderError>,
    provider_id: ProviderId,
    base_url: String,
    credentials: Option<Arc<dyn CredentialSource>>,
}

impl ChatCompletionsAdapter {
    /// `credentials` is `None` for keyless local servers.
    #[must_use]
    pub fn new(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: Option<Arc<dyn CredentialSource>>,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect_timeout);
        if let Some(idle_timeout) = idle_timeout {
            builder = builder.read_timeout(idle_timeout);
        }
        Self {
            client: builder
                .build()
                .map_err(|error| ProviderError::with_source(FailureKind::Transient, error)),
            provider_id,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            credentials,
        }
    }
}

impl Provider for ChatCompletionsAdapter {
    fn image_limits(&self, route: &crate::Route, image_count: usize) -> Option<ImageLimits> {
        // OpenRouter names models after their maker and passes their images on unchanged.
        match route.model.trim_start_matches('~').split_once('/')?.0 {
            "anthropic" => Some(ImageLimits::claude(image_count)),
            "openai" => Some(ImageLimits::OPENAI),
            _ => None,
        }
    }

    fn list_models(
        &self,
        route: &crate::Route,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<crate::ProviderModelList, ProviderError>> {
        let client = self.client.clone();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();
        let route = route.clone();
        Box::pin(async move {
            if route.provider != provider_id || route.endpoint().trim_end_matches('/') != base_url {
                return Err(ProviderError::UnsupportedCapability);
            }
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let secret = credentials
                .map(|credentials| {
                    let credential_ref = route
                        .credential
                        .as_ref()
                        .ok_or(ProviderError::Authentication)?;
                    credentials
                        .resolve(credential_ref)
                        .map_err(super::AuthError::into_provider_error)
                })
                .transpose()?;
            super::model_list::list_compatible_models(
                &client?,
                &base_url,
                secret.as_ref(),
                false,
                &cancellation,
            )
            .await
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let client = self.client.clone();
        let url = format!("{}/chat/completions", self.base_url);
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if request.route().provider != provider_id
                || request.route().endpoint().trim_end_matches('/') != base_url
            {
                return Err(ProviderError::InvalidRequest);
            }
            let client = client?;
            let tool_names = WireToolNames::new(request.tools())?;
            let mut builder = client
                .post(url)
                .header("content-type", "application/json")
                .json(&request_body(&request)?);
            builder = with_openrouter_attribution(builder, &base_url);
            let secret = match credentials {
                Some(credentials) => {
                    let credential_ref = request
                        .route()
                        .credential
                        .as_ref()
                        .ok_or(ProviderError::Authentication)?;
                    Some(
                        credentials
                            .resolve(credential_ref)
                            .map_err(super::AuthError::into_provider_error)?,
                    )
                }
                None => None,
            };
            if let Some(secret) = &secret {
                builder = builder.bearer_auth(secret.expose());
            }
            let response = send_cancellable(builder, &cancellation).await?;
            let response = checked_response(
                response,
                &cancellation,
                secret.as_ref().map(|secret| secret.expose()),
            )
            .await?;
            let state = StreamState {
                events: SseResponseStream::new(response, cancellation.clone()),
                cancellation,
                pending: VecDeque::new(),
                tool_names,
                tools: BTreeMap::new(),
                usage: TokenUsage::default(),
                max_output_tokens: request.max_output_tokens(),
                finish_reason: None,
                activity_seen: false,
                done: false,
            };
            Ok(
                Box::pin(futures_util::stream::unfold(state, |state| async move {
                    state.next_event().await
                })) as ProviderStream,
            )
        })
    }
}

/// OpenRouter lists apps that identify themselves; send these on OpenRouter requests only.
fn with_openrouter_attribution(
    builder: reqwest::RequestBuilder,
    base_url: &str,
) -> reqwest::RequestBuilder {
    if base_url == crate::DEFAULT_OPENROUTER_API_ENDPOINT {
        builder
            .header("HTTP-Referer", "https://github.com/drewling/hull")
            .header("X-OpenRouter-Title", "Hull")
    } else {
        builder
    }
}

pub(super) fn request_body(request: &ProviderRequest) -> Result<Value, ProviderError> {
    let names = WireToolNames::new(request.tools())?;
    let mut provider_ids = BTreeMap::new();
    let mut messages = Vec::new();
    let mut tool_images = Vec::new();
    for message in request.messages() {
        if message.role() != Role::Tool && !tool_images.is_empty() {
            messages.push(json!({"role": "user", "content": std::mem::take(&mut tool_images)}));
        }
        let mut text = Vec::new();
        let mut content = Vec::new();
        let mut has_media = false;
        let mut tool_calls = Vec::new();
        for block in message.content() {
            match block {
                ContentBlock::Text { text: part } => {
                    text.push(part.clone());
                    content.push(json!({"type":"text", "text":part}));
                }
                ContentBlock::Image { artifact } => {
                    if message.role() != Role::User {
                        return Err(ProviderError::UnsupportedCapability);
                    }
                    let (media_type, bytes) = request.image(artifact)?;
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    content.push(json!({"type":"image_url", "image_url":{"url":format!("data:{media_type};base64,{data}")}}));
                    has_media = true;
                }
                ContentBlock::File { artifact, name } => {
                    if message.role() != Role::User {
                        return Err(ProviderError::UnsupportedFile);
                    }
                    let bytes = request.file(artifact)?;
                    if !bytes.starts_with(b"%PDF-") {
                        let part = ProviderRequest::file_text(bytes, name)
                            .ok_or(ProviderError::UnsupportedFile)?;
                        content.push(json!({"type":"text", "text":part}));
                        text.push(part);
                        continue;
                    }
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    content.push(json!({"type":"file", "file":{"filename":name, "file_data":format!("data:application/pdf;base64,{data}")}}));
                    has_media = true;
                }
                ContentBlock::ToolCall(call) => {
                    if message.role() != Role::Assistant {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let provider_id = call
                        .provider_call_id()
                        .ok_or(ProviderError::InvalidRequest)?
                        .to_string();
                    provider_ids.insert(call.id(), provider_id.clone());
                    tool_calls.push(json!({
                        "id": provider_id,
                        "type": "function",
                        "function": {
                            "name": call.provider_wire_name().map_or_else(|| names.wire(call.name()), str::to_owned),
                            "arguments": call.arguments().to_string(),
                        },
                    }));
                }
                ContentBlock::ToolResult(result) => {
                    if message.role() != Role::Tool {
                        return Err(ProviderError::InvalidRequest);
                    }
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": provider_ids
                            .get(&result.call_id())
                            .ok_or(ProviderError::InvalidRequest)?,
                        "content": tool_result_text(result.outcome()),
                    }));
                    // Tool messages carry text only, so images follow in one user message.
                    for artifact in tool_result_images(result.outcome()) {
                        let (media_type, bytes) = request.image(artifact)?;
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        tool_images.push(json!({"type":"image_url", "image_url":{"url":format!("data:{media_type};base64,{data}")}}));
                    }
                }
            }
        }
        let role = match message.role() {
            Role::System => "system",
            Role::HookNote => return Err(ProviderError::InvalidRequest),
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool if text.is_empty() => continue,
            Role::Tool => return Err(ProviderError::InvalidRequest),
        };
        if text.is_empty() && tool_calls.is_empty() && !has_media {
            continue;
        }
        let mut wire = json!({ "role": role, "content": if has_media { json!(content) } else { json!(text.join("\n")) } });
        if !tool_calls.is_empty() {
            wire["tool_calls"] = Value::Array(tool_calls);
        }
        messages.push(wire);
    }
    if !tool_images.is_empty() {
        messages.push(json!({"role": "user", "content": tool_images}));
    }
    let mut body = json!({
        "model": request.route().model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let Some(max_tokens) = request.max_output_tokens() {
        body["max_tokens"] = json!(max_tokens);
    }
    if !request.tools().is_empty() {
        body["tools"] = Value::Array(
            request
                .tools()
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": names.wire(&tool.name),
                            "description": tool_description(tool),
                            "parameters": tool_parameters(tool),
                        },
                    })
                })
                .collect(),
        );
    }
    Ok(body)
}

struct ActiveTool {
    call_id: ProviderCallId,
    name: String,
    wire_name: String,
    arguments: String,
}

struct StreamState {
    events: SseResponseStream,
    cancellation: CancellationToken,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    tool_names: WireToolNames,
    tools: BTreeMap<u32, ActiveTool>,
    usage: TokenUsage,
    max_output_tokens: Option<u32>,
    finish_reason: Option<String>,
    activity_seen: bool,
    done: bool,
}

impl StreamState {
    async fn next_event(mut self) -> Option<(Result<ProviderEvent, ProviderError>, Self)> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                if matches!(
                    &event,
                    Ok(ProviderEvent::TextDelta(_)
                        | ProviderEvent::ReasoningSummaryDelta(_)
                        | ProviderEvent::ToolCallStarted { .. })
                ) {
                    self.activity_seen = true;
                }
                return Some((event, self));
            }
            if self.done {
                return None;
            }
            if self.cancellation.is_cancelled() {
                self.done = true;
                return Some((Err(ProviderError::Cancelled), self));
            }
            let outcome = match self.events.next_data().await {
                // Some servers close the stream without the `[DONE]` sentinel.
                Ok(None) if self.finish_reason.is_none() => Err(if self.tools.is_empty() {
                    ProviderError::StreamEnded {
                        after_activity: self.activity_seen,
                    }
                } else {
                    ProviderError::UnfinishedToolCall
                }),
                Ok(None) => self.finish(),
                Ok(Some(data)) if data.trim() == "[DONE]" => self.finish(),
                Ok(Some(data)) => self.consume(&data),
                Err(error) => Err(error),
            };
            if let Err(error) = outcome {
                self.done = true;
                self.pending.clear();
                self.pending.push_back(Err(error));
            }
        }
    }

    fn consume(&mut self, data: &str) -> Result<(), ProviderError> {
        let chunk: Value = serde_json::from_str(data).map_err(|_| ProviderError::Protocol)?;
        if let Some(error) = chunk.get("error") {
            return Err(map_api_error(error));
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| !usage.is_null()) {
            self.usage.input = usage["prompt_tokens"].as_u64().unwrap_or(0);
            self.usage.output = usage["completion_tokens"].as_u64().unwrap_or(0);
            self.usage.cache_read = usage
                .pointer("/prompt_tokens_details/cached_tokens")
                .and_then(Value::as_u64);
            // The API counts cached tokens inside `prompt_tokens`; report uncached input.
            self.usage.input = self
                .usage
                .input
                .saturating_sub(self.usage.cache_read.unwrap_or_default());
        }
        let Some(choice) = chunk.pointer("/choices/0") else {
            return Ok(());
        };
        if let Some(text) = choice
            .pointer("/delta/content")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            self.pending
                .push_back(Ok(ProviderEvent::TextDelta(text.to_owned())));
        }
        // OpenRouter sends `reasoning`; DeepSeek-style endpoints send `reasoning_content`.
        if let Some(text) = ["/delta/reasoning", "/delta/reasoning_content"]
            .into_iter()
            .find_map(|path| choice.pointer(path).and_then(Value::as_str))
            .filter(|text| !text.is_empty())
        {
            self.pending
                .push_back(Ok(ProviderEvent::ReasoningSummaryDelta(text.to_owned())));
        }
        for call in choice
            .pointer("/delta/tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            self.tool_call_delta(call)?;
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            if !matches!(reason, "length" | "content_filter") {
                self.complete_tools()?;
            }
            self.finish_reason = Some(reason.to_owned());
        }
        Ok(())
    }

    fn tool_call_delta(&mut self, call: &Value) -> Result<(), ProviderError> {
        // Gemini omits `index`; a new id then marks a new call.
        let index = match call.get("index").and_then(Value::as_u64) {
            Some(index) => u32::try_from(index).map_err(|_| ProviderError::Protocol)?,
            None => {
                let last = self.tools.keys().next_back().copied();
                match (last, call.get("id").is_some()) {
                    (Some(last), false) => last,
                    (Some(last), true) => last.saturating_add(1),
                    (None, _) => 0,
                }
            }
        };
        let fragment = call
            .pointer("/function/arguments")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(tool) = self.tools.get_mut(&index) {
            tool.arguments.push_str(fragment);
        } else {
            let wire_name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .ok_or(ProviderError::Protocol)?;
            let name = self
                .tool_names
                .get(wire_name)
                .ok_or(ProviderError::Protocol)?
                .clone();
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map_or_else(|| format!("call_{index}"), str::to_owned);
            let call_id = ProviderCallId::new(id)
                .map_err(|source| ProviderError::with_source(FailureKind::Other, source))?;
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
                    arguments: fragment.to_owned(),
                },
            );
        }
        if !fragment.is_empty() {
            self.pending
                .push_back(Ok(ProviderEvent::ToolCallArgumentsDelta {
                    index,
                    fragment: fragment.to_owned(),
                }));
        }
        Ok(())
    }

    fn complete_tools(&mut self) -> Result<(), ProviderError> {
        for (index, tool) in std::mem::take(&mut self.tools) {
            let arguments = if tool.arguments.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&tool.arguments)
                    .map_err(|source| ProviderError::with_source(FailureKind::Other, source))?
            };
            self.pending.push_back(Ok(ProviderEvent::ToolCallComplete {
                index,
                provider_call_id: tool.call_id,
                name: tool.name,
                wire_name: tool.wire_name,
                arguments,
            }));
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProviderError> {
        self.done = true;
        let reason = self.finish_reason.take().ok_or(ProviderError::Protocol)?;
        self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
        self.pending.push_back(match reason.as_str() {
            "length" => Err(ProviderError::MaxTokens {
                max_output_tokens: self.max_output_tokens.unwrap_or_default(),
            }),
            "content_filter" => Ok(ProviderEvent::Incomplete),
            _ => Ok(ProviderEvent::Completed),
        });
        Ok(())
    }
}

fn map_api_error(error: &Value) -> ProviderError {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| error.get("type").and_then(Value::as_str))
        .unwrap_or_default();
    if code.contains("rate_limit") {
        ProviderError::RateLimited { retry_after: None }
    } else if code.contains("context_length") {
        ProviderError::ContextWindowExceeded
    } else if code.contains("invalid_api_key") || code.contains("authentication") {
        ProviderError::Authentication
    } else if code.contains("invalid_request") {
        ProviderError::InvalidRequest
    } else if code.contains("server_error") || code.contains("overloaded") {
        ProviderError::Transient
    } else {
        ProviderError::Protocol
    }
}

#[cfg(test)]
mod tests;
