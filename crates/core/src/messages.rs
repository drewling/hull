use crate::{ArtifactRef, ContentHash, EffectId, MessageId, ProviderCallId, ToolCallId};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ContentBlock {
    Text { text: String },
    Image { artifact: ArtifactRef },
    ToolCall(ToolCall),
    ToolResult(ToolResult),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolCall {
    id: ToolCallId,
    name: String,
    arguments: JsonValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_call_id: Option<ProviderCallId>,
}

#[derive(Deserialize)]
struct ToolCallRepr {
    id: ToolCallId,
    name: String,
    arguments: JsonValue,
    #[serde(default)]
    provider_call_id: Option<ProviderCallId>,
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
        })
    }

    /// Attaches the native identifier needed to continue this provider's tool-call turn.
    #[must_use]
    pub fn with_provider_call_id(mut self, provider_call_id: ProviderCallId) -> Self {
        self.provider_call_id = Some(provider_call_id);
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum ToolOutcome {
    Success { content: Vec<ContentBlock> },
    Error { code: String, message: String },
    Denied { reason: String },
    Unknown { reason: String },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    call_id: ToolCallId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effect_id: Option<EffectId>,
    outcome: ToolOutcome,
}

impl ToolResult {
    #[must_use]
    pub const fn new(
        call_id: ToolCallId,
        effect_id: Option<EffectId>,
        outcome: ToolOutcome,
    ) -> Self {
        Self {
            call_id,
            effect_id,
            outcome,
        }
    }

    #[must_use]
    pub const fn call_id(&self) -> ToolCallId {
        self.call_id
    }

    #[must_use]
    pub const fn effect_id(&self) -> Option<EffectId> {
        self.effect_id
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
    content: Vec<ContentBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    covered_up_to: Option<MessageId>,
}

impl Message {
    #[must_use]
    pub const fn new(id: MessageId, role: Role, content: Vec<ContentBlock>) -> Self {
        Self {
            id,
            role,
            content,
            covered_up_to: None,
        }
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
