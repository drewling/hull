use crate::{ArtifactRef, ContentHash, MessageId, ProviderCallId, ToolCallId};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    HookNote,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ContentBlock {
    Text { text: String },
    Image { artifact: ArtifactRef },
    File { artifact: ArtifactRef, name: String },
    ToolCall(ToolCall),
    ToolResult(ToolResult),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolCall {
    id: ToolCallId,
    name: String,
    arguments: JsonValue,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_call_id: Option<ProviderCallId>,
    /// The provider-visible tool name, retained so a later request can replay the same call.
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_wire_name: Option<String>,
    /// Opaque provider reasoning items sent before this call, replayed in order within the turn.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    provider_reasoning: Vec<JsonValue>,
}

#[derive(Deserialize)]
struct ToolCallRepr {
    id: ToolCallId,
    name: String,
    arguments: JsonValue,
    provider_call_id: Option<ProviderCallId>,
    provider_wire_name: Option<String>,
    #[serde(default)]
    provider_reasoning: Vec<JsonValue>,
}

impl<'de> Deserialize<'de> for ToolCall {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let representation = ToolCallRepr::deserialize(deserializer)?;
        let mut call = Self::new(
            representation.id,
            representation.name,
            representation.arguments,
        )
        .map_err(serde::de::Error::custom)?;
        call.provider_call_id = representation.provider_call_id;
        call.provider_wire_name = representation.provider_wire_name;
        call.provider_reasoning = representation.provider_reasoning;
        Ok(call)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("tool name must not be empty")]
pub struct InvalidToolName;

impl ToolCall {
    /// Creates a tool proposal with a non-empty name.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidToolName`] when `name` contains only whitespace.
    pub fn new(
        id: ToolCallId,
        name: impl Into<String>,
        arguments: JsonValue,
    ) -> Result<Self, InvalidToolName> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(InvalidToolName);
        }
        Ok(Self {
            id,
            name,
            arguments,
            provider_call_id: None,
            provider_wire_name: None,
            provider_reasoning: Vec::new(),
        })
    }

    /// Attaches the native identifier needed to continue this provider's tool-call turn.
    #[must_use]
    pub fn with_provider_call_id(mut self, provider_call_id: ProviderCallId) -> Self {
        self.provider_call_id = Some(provider_call_id);
        self
    }

    /// Attaches the provider-visible name needed to replay this tool call in a later request.
    #[must_use]
    pub fn with_provider_wire_name(mut self, provider_wire_name: String) -> Self {
        self.provider_wire_name = Some(provider_wire_name);
        self
    }

    /// Attaches the provider's opaque reasoning items that preceded this call.
    #[must_use]
    pub fn with_provider_reasoning(mut self, provider_reasoning: Vec<JsonValue>) -> Self {
        self.provider_reasoning = provider_reasoning;
        self
    }

    #[must_use]
    pub const fn id(&self) -> ToolCallId {
        self.id
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub const fn arguments(&self) -> &JsonValue {
        &self.arguments
    }

    #[must_use]
    pub fn provider_call_id(&self) -> Option<&ProviderCallId> {
        self.provider_call_id.as_ref()
    }

    #[must_use]
    pub fn provider_wire_name(&self) -> Option<&str> {
        self.provider_wire_name.as_deref()
    }

    #[must_use]
    pub fn provider_reasoning(&self) -> &[JsonValue] {
        &self.provider_reasoning
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum ToolOutcome {
    Success { content: Vec<ContentBlock> },
    Error { code: String, message: String },
    Denied { reason: String },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    call_id: ToolCallId,
    outcome: ToolOutcome,
}

impl ToolResult {
    #[must_use]
    pub const fn new(call_id: ToolCallId, outcome: ToolOutcome) -> Self {
        Self { call_id, outcome }
    }

    #[must_use]
    pub const fn call_id(&self) -> ToolCallId {
        self.call_id
    }

    #[must_use]
    pub const fn outcome(&self) -> &ToolOutcome {
        &self.outcome
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    id: MessageId,
    role: Role,
    /// Shared so cloning a message for history, counting or dispatch does not copy its content.
    content: Arc<[ContentBlock]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sender_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_text: Option<String>,
    /// The readable reasoning summary the model shared before this message; never sent back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    covered_up_to: Option<MessageId>,
}

impl Message {
    #[must_use]
    pub fn new(id: MessageId, role: Role, content: Vec<ContentBlock>) -> Self {
        Self {
            id,
            role,
            content: content.into(),
            sender_label: None,
            display_text: None,
            reasoning_summary: None,
            covered_up_to: None,
        }
    }

    /// Attaches the reasoning summary shown with this message; blank summaries are dropped.
    #[must_use]
    pub fn with_reasoning_summary(mut self, summary: &str) -> Self {
        let summary = summary.trim();
        self.reasoning_summary = (!summary.is_empty()).then(|| summary.to_owned());
        self
    }

    #[must_use]
    pub fn reasoning_summary(&self) -> Option<&str> {
        self.reasoning_summary.as_deref()
    }

    #[must_use]
    pub fn with_sender_label(mut self, label: String) -> Self {
        self.sender_label = Some(label);
        self
    }

    #[must_use]
    pub fn sender_label(&self) -> Option<&str> {
        self.sender_label.as_deref()
    }

    /// Sets a user-facing summary without changing the content sent to the model.
    #[must_use]
    pub fn with_display_text(mut self, text: String) -> Self {
        self.display_text = Some(text);
        self
    }

    /// Returns the user-facing summary, when the original content is internal context.
    #[must_use]
    pub fn display_text(&self) -> Option<&str> {
        self.display_text.as_deref()
    }

    #[must_use]
    pub fn with_covered_up_to(mut self, message: MessageId) -> Self {
        self.covered_up_to = Some(message);
        self
    }

    #[must_use]
    pub const fn id(&self) -> MessageId {
        self.id
    }

    #[must_use]
    pub const fn role(&self) -> Role {
        self.role
    }

    #[must_use]
    pub const fn covered_up_to(&self) -> Option<MessageId> {
        self.covered_up_to
    }

    #[must_use]
    pub fn content(&self) -> &[ContentBlock] {
        &self.content
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    pub version: u32,
    pub schema: JsonValue,
    pub schema_hash: ContentHash,
}
