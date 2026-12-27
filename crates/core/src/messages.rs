use crate::{
    ArtifactRef, ContentHash, DecisionResponsePayload, DecisionValue, MessageId, ProjectFolders,
    ProviderCallId, ToolCallId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    HookNote,
    User,
    Assistant,
    Tool,
}

/// Identifies a Runtime-generated diagnostic that is retained for display but never model input.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDiagnostic {
    InstructionWarning,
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

impl ContentBlock {
    /// Visit saved images in display order, including nested tool results.
    pub fn visit_images<'a>(&'a self, visit: &mut impl FnMut(&'a ArtifactRef)) {
        match self {
            Self::Image { artifact } => visit(artifact),
            Self::ToolResult(result) => {
                if let ToolOutcome::Success { content } = result.outcome() {
                    for block in content {
                        block.visit_images(visit);
                    }
                }
            }
            Self::Text { .. } | Self::File { .. } | Self::ToolCall(_) => {}
        }
    }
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

    /// Removes an argument sent as `null`, or an empty string when its scope has a default.
    pub fn omit_blank_argument(&mut self, name: &str, allow_empty: bool) {
        if let Some(arguments) = self.arguments.as_object_mut()
            && arguments
                .get(name)
                .is_some_and(|value| value.is_null() || (allow_empty && value == ""))
        {
            arguments.remove(name);
        }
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

impl ToolOutcome {
    /// The error code of a call Hull did not run because its turn was already waiting on the
    /// user. It is a pause, not a failure.
    pub const AWAITING_USER: &str = "awaiting_user";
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

/// The folders and working directory in effect when an assistant message was committed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MessagePathContext {
    pub folders: ProjectFolders,
    pub working_directory: PathBuf,
}

/// The sender of a message about a background command.
pub const COMMAND_SENDER: &str = "Background command";
/// How the message that brings a finished command's result starts.
pub const COMMAND_FINISHED: &str = "Background command finished.";
const COMMAND_STOPPED: &str = "Background command tracking stopped.";

const ANSWERED: &str =
    "your earlier question for this task. Use this structured response to continue the same work:";

/// The results in a saved shell completion, as the model reads them.
fn command_results(context: &JsonValue) -> String {
    let results = context["results"].as_array().map_or(&[][..], Vec::as_slice);
    results
        .iter()
        .map(|entry| {
            let result = &entry["result"];
            format!(
                "{COMMAND_FINISHED} status {}; exit code {}; {} bytes of output. Its durable result is:\n{}",
                result["status"].as_str().unwrap_or("unknown"),
                result["exit_code"]
                    .as_i64()
                    .map_or("none".to_owned(), |code| code.to_string()),
                result["output_bytes"].as_u64().unwrap_or(0),
                result
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What the person who answered saw: their answer and note.
fn answer_display(context: &JsonValue) -> Option<String> {
    let response =
        serde_json::from_value::<DecisionResponsePayload>(context.get("response")?.clone()).ok()?;
    let selected = context
        .get("selected_option")
        .and_then(JsonValue::as_str)
        .unwrap_or("Answer");
    let answer = match response {
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(value),
        } => value,
        DecisionResponsePayload::ResolveBlock { answer } => answer,
        DecisionResponsePayload::Reject {
            reason: Some(reason),
        } => reason,
        DecisionResponsePayload::Defer { until: Some(until) } => format!("{selected}: {until}"),
        _ => selected.to_owned(),
    };
    let note = context
        .get("note")
        .and_then(JsonValue::as_str)
        .filter(|note| !note.trim().is_empty());
    Some(match note {
        Some(note) => format!("{answer}\n\n{note}"),
        None => answer,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "MessageRepr", into = "MessageRepr")]
pub struct Message {
    id: MessageId,
    role: Role,
    /// Shared so cloning a message for history, counting or dispatch does not copy its content.
    content: Arc<[ContentBlock]>,
    /// Boxed because most messages have none, and a long history holds many messages.
    notes: Option<Box<MessageNotes>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct MessageNotes {
    sender_label: Option<String>,
    display_text: Option<String>,
    /// The readable reasoning summary the model shared before this message; never sent back.
    reasoning_summary: Option<String>,
    covered_up_to: Option<MessageId>,
    path_context: Option<MessagePathContext>,
    diagnostic: Option<MessageDiagnostic>,
    side_reply: bool,
}

/// The stored shape of a [`Message`].
#[derive(Serialize, Deserialize)]
struct MessageRepr {
    id: MessageId,
    role: Role,
    content: Arc<[ContentBlock]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sender_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    covered_up_to: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path_context: Option<MessagePathContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diagnostic: Option<MessageDiagnostic>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    side_reply: bool,
}

impl From<MessageRepr> for Message {
    fn from(repr: MessageRepr) -> Self {
        let notes = MessageNotes {
            sender_label: repr.sender_label,
            display_text: repr.display_text,
            reasoning_summary: repr.reasoning_summary,
            covered_up_to: repr.covered_up_to,
            path_context: repr.path_context,
            diagnostic: repr.diagnostic,
            side_reply: repr.side_reply,
        };
        Self {
            id: repr.id,
            role: repr.role,
            content: repr.content,
            notes: (notes != MessageNotes::default()).then(|| Box::new(notes)),
        }
    }
}

impl From<Message> for MessageRepr {
    fn from(message: Message) -> Self {
        let notes = message.notes.map(|notes| *notes).unwrap_or_default();
        Self {
            id: message.id,
            role: message.role,
            content: message.content,
            sender_label: notes.sender_label,
            display_text: notes.display_text,
            reasoning_summary: notes.reasoning_summary,
            covered_up_to: notes.covered_up_to,
            path_context: notes.path_context,
            diagnostic: notes.diagnostic,
            side_reply: notes.side_reply,
        }
    }
}

impl Message {
    #[must_use]
    pub fn new(id: MessageId, role: Role, content: Vec<ContentBlock>) -> Self {
        Self {
            id,
            role,
            content: content.into(),
            notes: None,
        }
    }

    /// A new message holding one block of text.
    #[must_use]
    pub fn from_text(role: Role, text: impl Into<String>) -> Self {
        Self::new(
            MessageId::new(),
            role,
            vec![ContentBlock::Text { text: text.into() }],
        )
    }

    /// Tells a seat that quitting stopped its background command, so no result will come.
    #[must_use]
    pub fn command_stopped_by_quit(id: MessageId, shell_task: &str) -> Self {
        Self::new(
            id,
            Role::User,
            vec![ContentBlock::Text {
                text: format!(
                    "{COMMAND_STOPPED} Hull quit while command {shell_task} was still running and stopped tracking it. No result will arrive in Hull, its exit status is unknown, and any output Hull recorded is partial. Do not run it again unless the user asks."
                ),
            }],
        )
        .with_sender_label(COMMAND_SENDER.to_owned())
    }

    /// What a seat reads when its finished background command or answered question comes back.
    /// `context` is what was saved for it.
    #[must_use]
    pub fn continuation(id: MessageId, context: &str) -> Self {
        let data: JsonValue = serde_json::from_str(context).unwrap_or_default();
        let message = |text| Self::new(id, Role::User, vec![ContentBlock::Text { text }]);
        if data["kind"] == "shell_completion" {
            // The turn that reads it may not hold the original call, and providers reject a tool
            // result without one, so it reads as a message.
            return message(command_results(&data)).with_sender_label(COMMAND_SENDER.to_owned());
        }
        let away = data["source"] == "away";
        let source = if away {
            "Hull in Away mode answered"
        } else {
            "The user answered"
        };
        let mut answer = message(format!("{source} {ANSWERED}\n{context}"));
        if let Some(display) = answer_display(&data) {
            answer = answer.with_display_text(display);
        }
        if away {
            answer = answer.with_sender_label("Hull, while you were away".to_owned());
        }
        answer
    }

    /// Whether Hull added this to tell a seat how its background command ended. The chat shows
    /// that on the command instead.
    #[must_use]
    pub fn is_command_result(&self) -> bool {
        self.sender_label() == Some(COMMAND_SENDER)
            && matches!(self.content(), [ContentBlock::Text { text }]
                if text.starts_with(COMMAND_FINISHED) || text.starts_with(COMMAND_STOPPED))
    }

    /// This message with one more block of text, for a copy sent to a model.
    #[must_use]
    pub fn with_added_text(mut self, text: &str) -> Self {
        let mut content = self.content.to_vec();
        content.push(ContentBlock::Text {
            text: text.to_owned(),
        });
        self.content = content.into();
        self
    }

    #[must_use]
    pub fn with_path_context(mut self, context: MessagePathContext) -> Self {
        self.notes_mut().path_context = Some(context);
        self
    }

    #[must_use]
    pub fn path_context(&self) -> Option<&MessagePathContext> {
        self.notes.as_ref()?.path_context.as_ref()
    }

    fn notes_mut(&mut self) -> &mut MessageNotes {
        self.notes.get_or_insert_default()
    }

    /// Attaches the reasoning summary shown with this message; blank summaries are dropped.
    #[must_use]
    pub fn with_reasoning_summary(mut self, summary: &str) -> Self {
        let summary = summary.trim();
        if !summary.is_empty() || self.notes.is_some() {
            self.notes_mut().reasoning_summary = (!summary.is_empty()).then(|| summary.to_owned());
        }
        self
    }

    #[must_use]
    pub fn reasoning_summary(&self) -> Option<&str> {
        self.notes.as_ref()?.reasoning_summary.as_deref()
    }

    #[must_use]
    pub fn with_sender_label(mut self, label: String) -> Self {
        self.notes_mut().sender_label = Some(label);
        self
    }

    #[must_use]
    pub fn sender_label(&self) -> Option<&str> {
        self.notes.as_ref()?.sender_label.as_deref()
    }

    /// Sets a user-facing summary without changing the content sent to the model.
    #[must_use]
    pub fn with_display_text(mut self, text: String) -> Self {
        self.notes_mut().display_text = Some(text);
        self
    }

    /// Returns the user-facing summary, when the original content is internal context.
    #[must_use]
    pub fn display_text(&self) -> Option<&str> {
        self.notes.as_ref()?.display_text.as_deref()
    }

    #[must_use]
    pub fn with_diagnostic(mut self, diagnostic: MessageDiagnostic) -> Self {
        self.notes_mut().diagnostic = Some(diagnostic);
        self
    }

    #[must_use]
    pub fn diagnostic(&self) -> Option<MessageDiagnostic> {
        self.notes.as_ref().and_then(|notes| notes.diagnostic)
    }

    /// Marks an answer given beside a running turn, which leaves the turn's tool calls running.
    #[must_use]
    pub fn as_side_reply(mut self) -> Self {
        self.notes_mut().side_reply = true;
        self
    }

    #[must_use]
    pub fn is_side_reply(&self) -> bool {
        self.notes.as_ref().is_some_and(|notes| notes.side_reply)
    }

    #[must_use]
    pub fn with_covered_up_to(mut self, message: MessageId) -> Self {
        self.notes_mut().covered_up_to = Some(message);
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
    pub fn covered_up_to(&self) -> Option<MessageId> {
        self.notes.as_ref()?.covered_up_to
    }

    /// Replace tool outcomes in a prompt copy without changing the saved message or its notes.
    /// The shared content is copied only when an outcome changes.
    pub fn project_tool_results(
        &mut self,
        mut replacement: impl FnMut(&ToolResult) -> Option<ToolOutcome>,
    ) {
        let replacements: Vec<_> = self
            .content
            .iter()
            .enumerate()
            .filter_map(|(index, block)| match block {
                ContentBlock::ToolResult(result) => {
                    replacement(result).map(|outcome| (index, outcome))
                }
                _ => None,
            })
            .collect();
        if replacements.is_empty() {
            return;
        }
        let content = Arc::make_mut(&mut self.content);
        for (index, outcome) in replacements {
            if let Some(ContentBlock::ToolResult(result)) = content.get_mut(index) {
                result.outcome = outcome;
            }
        }
    }

    /// Drops opaque provider reasoning from a prompt copy while keeping each tool call intact.
    ///
    /// Provider reasoning is only valid for the in-progress exchange that produced it. Call this
    /// on replayed history, never on the message kept in the transcript.
    pub fn clear_provider_reasoning(&mut self) {
        let replacements: Vec<_> = self
            .content
            .iter()
            .enumerate()
            .filter_map(|(index, block)| match block {
                ContentBlock::ToolCall(call) if !call.provider_reasoning.is_empty() => Some(index),
                _ => None,
            })
            .collect();
        if replacements.is_empty() {
            return;
        }
        let content = Arc::make_mut(&mut self.content);
        for index in replacements {
            if let Some(ContentBlock::ToolCall(call)) = content.get_mut(index) {
                call.provider_reasoning.clear();
            }
        }
    }

    /// Replace attachments in a prompt copy, preserving the saved message and its notes.
    pub fn project_attachments(
        &mut self,
        mut replacement: impl FnMut(&ContentBlock) -> Option<String>,
    ) {
        fn project(
            blocks: &mut [ContentBlock],
            replacement: &mut impl FnMut(&ContentBlock) -> Option<String>,
        ) {
            for block in blocks {
                match block {
                    ContentBlock::Image { .. } | ContentBlock::File { .. } => {
                        if let Some(text) = replacement(block) {
                            *block = ContentBlock::Text { text };
                        }
                    }
                    ContentBlock::ToolResult(result) => {
                        if let ToolOutcome::Success { content } = &mut result.outcome {
                            project(content, replacement);
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.content.iter().any(|block| {
            matches!(
                block,
                ContentBlock::Image { .. }
                    | ContentBlock::File { .. }
                    | ContentBlock::ToolResult(_)
            )
        }) {
            project(Arc::make_mut(&mut self.content), &mut replacement);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clearing_provider_reasoning_keeps_the_tool_call_and_saved_copy() {
        let call = ToolCall::new(ToolCallId::new(), "shell", json!({"command": "pwd"}))
            .unwrap()
            .with_provider_reasoning(vec![json!({"encrypted_content": "opaque"})]);
        let saved = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        );
        let mut projected = saved.clone();

        projected.clear_provider_reasoning();

        let ContentBlock::ToolCall(projected_call) = &projected.content()[0] else {
            panic!("tool call");
        };
        assert!(projected_call.provider_reasoning().is_empty());
        let ContentBlock::ToolCall(saved_call) = &saved.content()[0] else {
            panic!("tool call");
        };
        assert_eq!(
            saved_call.provider_reasoning(),
            &[json!({"encrypted_content": "opaque"})]
        );
        assert_eq!(saved_call.id(), projected_call.id());
        assert_eq!(saved_call.arguments(), projected_call.arguments());
    }
}
