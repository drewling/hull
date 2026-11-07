#[allow(clippy::wildcard_imports)]
use super::*;

pub(crate) fn has_hook_completion(messages: &[Message]) -> bool {
    messages.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.starts_with("hull_hook.SessionStartComplete:"))
            })
    })
}

pub(crate) fn hook_diagnostic_message(source: &str, detail: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::System,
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
        ToolOutcome::Unknown { .. } => "unknown",
        ToolOutcome::Cancelled => "cancelled",
    }
}

pub(crate) const fn tool_call_activity_outcome(outcome: &ToolOutcome) -> ToolCallActivityOutcome {
    match outcome {
        ToolOutcome::Success { .. } => ToolCallActivityOutcome::Success,
        ToolOutcome::Error { .. } => ToolCallActivityOutcome::Error,
        ToolOutcome::Denied { .. } => ToolCallActivityOutcome::Denied,
        ToolOutcome::Unknown { .. } => ToolCallActivityOutcome::Unknown,
        ToolOutcome::Cancelled => ToolCallActivityOutcome::Cancelled,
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
