use crate::{DEFAULT_SEAT_SYSTEM_PROMPT, ProviderRegistration, ProviderRequestDefaults, Route};
use hull_core::{AttemptId, ContentBlock, Message, Role, RunContext, Scope};
use hull_providers::ProviderEffort;
use tokio_util::sync::CancellationToken;

pub(super) struct GenerationActivation {
    pub(super) attempt: AttemptId,
    pub(super) scope: Option<Scope>,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) fallbacks:
        std::vec::IntoIter<(Route, ProviderRegistration, ProviderRequestDefaults)>,
    pub(super) context: RunContext,
    pub(super) transcript_history: Vec<Message>,
    pub(super) continues_work: bool,
    pub(super) prior_chat_history: Vec<Message>,
    pub(super) default_system_message: Message,
    pub(super) cancellation: CancellationToken,
}

pub(super) fn default_system_message(prompt: &str) -> Message {
    Message::from_text(Role::System, prompt.to_owned())
}

/// Returns whether a message is Runtime's built-in seat system prompt.
#[must_use]
pub fn is_default_seat_system_message(message: &Message) -> bool {
    is_single_text_system_message(message, DEFAULT_SEAT_SYSTEM_PROMPT)
        || is_single_text_system_message(message, crate::tools::host::HULL_LEAD_PROMPT)
}

fn is_single_text_system_message(message: &Message, expected_text: &str) -> bool {
    message.role() == Role::System
        && matches!(message.content(), [ContentBlock::Text { text }] if text == expected_text)
}

pub(super) fn transcript_without_builtin_prompt(transcript_history: &[Message]) -> Vec<Message> {
    transcript_history
        .iter()
        .filter(|message| !is_default_seat_system_message(message))
        .filter(|message| !crate::prompt_context::is_instruction_warning(message))
        .cloned()
        .collect()
}
