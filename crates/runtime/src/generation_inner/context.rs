use crate::{ContentBlock, Message, Role, context_compaction, generation_activation};
use std::collections::HashSet;

pub(super) struct RouteContext {
    pub(super) protected: Vec<Message>,
    pub(super) history: Vec<Message>,
    pub(super) current_transcript_ids: HashSet<hull_core::MessageId>,
    pub(super) last_anchor: Option<hull_core::MessageId>,
    /// The reminder of a request an earlier turn read, which is for this turn only.
    pub(super) reminder: Option<hull_core::MessageId>,
}

pub(super) fn prepare_route_context(
    prompt_messages: &[Message],
    prior_chat_history: &[Message],
    messages: &[Message],
    transcript_history: &[Message],
) -> RouteContext {
    let prior = context_compaction::covered_summary_projection(prior_chat_history);
    let request_ids = messages.iter().map(Message::id).collect::<HashSet<_>>();
    let raw_transcript = crate::transcript_artifacts::unique_messages_by_id(
        generation_activation::transcript_without_builtin_prompt(transcript_history)
            .into_iter()
            .filter(|message| !request_ids.contains(&message.id()))
            .collect(),
    );
    let projected = context_compaction::covered_summary_projection(&raw_transcript);
    let mut transcript_ids = projected.iter().map(Message::id).collect::<HashSet<_>>();
    transcript_ids.extend(prior_chat_history.iter().map(Message::id));
    let mut protected = prompt_messages
        .iter()
        .filter(|message| !transcript_ids.contains(&message.id()))
        .cloned()
        .collect::<Vec<_>>();
    let mut last_anchor = projected
        .last()
        .map(Message::id)
        .or_else(|| {
            messages
                .iter()
                .rev()
                .find(|message| !prior.iter().any(|item| item.id() == message.id()))
                .map(Message::id)
        })
        .or_else(|| prior.last().map(Message::id))
        .or_else(|| prompt_messages.last().map(Message::id));
    protected.extend(
        projected
            .iter()
            .filter(|message| message.role() == Role::System)
            .cloned(),
    );
    let current_transcript_ids = raw_transcript.iter().map(Message::id).collect();
    let mut history = prior_chat_history.to_vec();
    // The request sits above whatever that turn said last. The model must end on what to answer.
    let reminder = messages
        .iter()
        .find(|message| {
            message.sender_label().is_some()
                && prior_chat_history
                    .iter()
                    .any(|prior| prior.id() == message.id())
        })
        .map(|message| {
            let mut content = vec![ContentBlock::Text {
                text: "An earlier turn read this message and ended without answering it. Answer it now. Check the previous result and tool history. Do only unfinished work. Verify uncertain side effects before retrying.".into(),
            }];
            content.extend(message.content().iter().cloned());
            Message::new(hull_core::MessageId::new(), Role::User, content)
        });
    let reminder_id = reminder.as_ref().map(Message::id);
    last_anchor = reminder_id.or(last_anchor);
    history.extend(reminder);
    history.extend(
        raw_transcript
            .into_iter()
            .filter(|message| message.role() != Role::System || message.covered_up_to().is_some()),
    );
    RouteContext {
        protected,
        history,
        current_transcript_ids,
        last_anchor,
        reminder: reminder_id,
    }
}
