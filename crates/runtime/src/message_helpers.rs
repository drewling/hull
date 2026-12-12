use super::*;

pub(crate) fn hook_diagnostic_message(source: &str, detail: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: format!("Hook diagnostic from {source}: {detail}"),
        }],
    )
}

/// What prompt hooks see for this submission: its text, or a name-only note for each attachment
/// when it has none. Never an earlier message, and never file contents.
pub(crate) fn latest_user_prompt(messages: &[Message]) -> Option<String> {
    let message = messages
        .iter()
        .rev()
        .find(|message| message.role() == Role::User)?;
    let text = message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !text.trim().is_empty() {
        return Some(text);
    }
    let notes = message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Image { .. } => Some("[image attachment]".to_owned()),
            ContentBlock::File { name, .. } => Some(format!("[file attachment: {name}]")),
            _ => None,
        })
        .collect::<Vec<_>>();
    (!notes.is_empty()).then(|| notes.join("\n"))
}

/// The words a person typed, ahead of any files attached to them. A message with a second text
/// block (an expanded command layer) or a tool block has no such text.
pub(crate) fn typed_text_with_attachments(
    content: &[ContentBlock],
) -> Option<(&str, &[ContentBlock])> {
    let [ContentBlock::Text { text }, attachments @ ..] = content else {
        return None;
    };
    attachments
        .iter()
        .all(|block| {
            matches!(
                block,
                ContentBlock::Image { .. } | ContentBlock::File { .. }
            )
        })
        .then_some((text.as_str(), attachments))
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
