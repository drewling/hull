use crate::{Message, Role, context_compaction, generation_activation, hook_runtime};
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
    let prior_hook_call_ids = hook_runtime::hook_audit_call_ids(&prior_history);
    let mut conversation = prompt_messages.to_vec();
    conversation.extend(
        prior_history
            .iter()
            .filter(|message| !hook_runtime::is_hook_audit_message(message, &prior_hook_call_ids))
            .cloned(),
    );
    conversation.extend(messages.iter().cloned());

    let hook_call_ids = hook_runtime::hook_audit_call_ids(transcript_history);
    let request_message_ids = messages.iter().map(Message::id).collect::<HashSet<_>>();
    let raw_projected_transcript = crate::transcript_artifacts::unique_messages_by_id(
        generation_activation::transcript_without_builtin_prompt(transcript_history)
            .into_iter()
            .filter(|message| !request_message_ids.contains(&message.id()))
            .collect(),
    );
    let projected_transcript =
        context_compaction::covered_summary_projection(&raw_projected_transcript)
            .into_iter()
            .filter(|message| !hook_runtime::is_hook_audit_message(message, &hook_call_ids))
            .collect::<Vec<_>>();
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
        .collect::<Vec<_>>();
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

    let raw_hook_call_ids = hook_runtime::hook_audit_call_ids(raw_projected_transcript);
    let mut history = prior_chat_history.to_vec();
    history.extend(
        raw_projected_transcript
            .iter()
            .filter(|message| {
                message.role() != Role::System
                    || hook_runtime::is_hook_audit_message(message, &raw_hook_call_ids)
            })
            .cloned(),
    );

    CompactionContext {
        protected_messages,
        history,
    }
}
