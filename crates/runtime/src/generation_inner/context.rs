use crate::{Message, Role, context_compaction, generation_activation};
use std::collections::HashSet;

pub(super) struct RouteContext {
    pub(super) conversation: Vec<Message>,
    pub(super) raw_projected_transcript: Vec<Message>,
    pub(super) projected_transcript: Vec<Message>,
}

pub(super) struct CompactionContext {
    pub(super) protected_messages: Vec<Message>,
    pub(super) history: Vec<Message>,
}

pub(super) fn prepare_route_context(
    prompt_messages: &[Message],
    prior_chat_history: &[Message],
    messages: &[Message],
    transcript_history: &[Message],
) -> RouteContext {
    let prior_history = context_compaction::covered_summary_projection(prior_chat_history);
    let mut conversation = prompt_messages.to_vec();
    conversation.extend(prior_history.iter().cloned());
    conversation.extend(
        messages
            .iter()
            .filter(|message| !prior_history.iter().any(|prior| prior.id() == message.id()))
            .cloned(),
    );

    let request_message_ids = messages.iter().map(Message::id).collect::<HashSet<_>>();
    let raw_projected_transcript = crate::transcript_artifacts::unique_messages_by_id(
        generation_activation::transcript_without_builtin_prompt(transcript_history)
            .into_iter()
            .filter(|message| !request_message_ids.contains(&message.id()))
            .collect(),
    );
    let projected_transcript =
        context_compaction::covered_summary_projection(&raw_projected_transcript);
    conversation.extend(projected_transcript.iter().cloned());

    RouteContext {
        conversation,
        raw_projected_transcript,
        projected_transcript,
    }
}

pub(super) fn prepare_compaction_context(
    conversation: &[Message],
    projected_transcript: &[Message],
    prior_chat_history: &[Message],
    raw_projected_transcript: &[Message],
) -> CompactionContext {
    let mut transcript_ids = projected_transcript
        .iter()
        .map(Message::id)
        .collect::<HashSet<_>>();
    transcript_ids.extend(prior_chat_history.iter().map(Message::id));
    let mut protected_messages = conversation
        .iter()
        .filter(|message| !transcript_ids.contains(&message.id()))
        .cloned()
        .collect::<Vec<_>>();
    protected_messages.extend(
        projected_transcript
            .iter()
            .filter(|message| message.role() == Role::System)
            .cloned(),
    );

    let mut history = prior_chat_history.to_vec();
    history.extend(
        raw_projected_transcript
            .iter()
            .filter(|message| message.role() != Role::System || message.covered_up_to().is_some())
            .cloned(),
    );

    CompactionContext {
        protected_messages,
        history,
    }
}
