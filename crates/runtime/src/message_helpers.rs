use super::*;

pub(crate) fn hook_event_notes<'a>(
    messages: &'a [Message],
    event: &'static str,
) -> impl DoubleEndedIterator<Item = &'a str> {
    messages
        .iter()
        .filter(|message| message.role() == Role::HookNote)
        .flat_map(Message::content)
        .filter_map(move |block| match block {
            ContentBlock::Text { text } => text.strip_prefix(event)?.strip_prefix(": "),
            _ => None,
        })
}

pub(crate) fn has_hook_completion(messages: &[Message]) -> bool {
    hook_event_notes(messages, "SessionStart").any(|text| {
        text.strip_prefix("completed (")
            .and_then(|count| count.strip_suffix(" handler(s))"))
            .is_some_and(|count| count.parse::<usize>().is_ok())
    })
}

pub(crate) fn hook_diagnostic_message(source: &str, detail: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: format!("Hook diagnostic from {source}: {detail}"),
        }],
    )
}

pub(crate) fn latest_user_prompt(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| {
        if message.role() != Role::User {
            return None;
        }
        let text = message
            .content()
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        (!text.trim().is_empty()).then_some(text)
    })
}

pub(crate) const fn tool_outcome_class(outcome: &ToolOutcome) -> &'static str {
    match outcome {
        ToolOutcome::Success { .. } => "success",
        ToolOutcome::Error { .. } => "error",
        ToolOutcome::Denied { .. } => "denied",
        ToolOutcome::Cancelled => "cancelled",
    }
}

pub(crate) async fn close_mcp_sessions(sessions: &[Arc<McpSession>]) -> Result<(), McpError> {
    let mut first_error = None;
    for session in sessions {
        if let Err(error) = session.close().await
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_successful_session_start_handler_is_not_event_completion() {
        let note = |text: &str| {
            Message::new(
                MessageId::new(),
                Role::HookNote,
                vec![ContentBlock::Text { text: text.into() }],
            )
        };
        assert!(!has_hook_completion(&[note("SessionStart: completed")]));
        assert!(!has_hook_completion(&[note(
            "SessionStart: completed (1 handler(s)) extra"
        )]));
        assert!(has_hook_completion(&[note(
            "SessionStart: completed (2 handler(s))"
        )]));
    }
}
