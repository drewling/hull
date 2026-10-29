//! Hook bookkeeping must not become authoritative conversation input on replay.

use hull_core::{ContentBlock, Message, Role, ToolCallId};
use std::collections::HashSet;

fn is_audit_call(name: &str) -> bool {
    matches!(
        name,
        "hull_hook.SessionStart"
            | "hull_hook.UserPromptSubmit"
            | "hull_hook.PreToolUse"
            | "hull_hook.PreCompact"
    )
}

pub(crate) fn hook_audit_call_ids(messages: &[Message]) -> HashSet<ToolCallId> {
    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) if is_audit_call(call.name()) => Some(call.id()),
            _ => None,
        })
        .collect()
}

pub(crate) fn is_hook_audit_message(
    message: &Message,
    hook_call_ids: &HashSet<ToolCallId>,
) -> bool {
    match message.role() {
        Role::Assistant => message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call) if is_audit_call(call.name()))
        }),
        Role::Tool => message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result) if hook_call_ids.contains(&result.call_id()))
        }),
        Role::System => message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.starts_with("hull_hook.SessionStartComplete:")
                    || text.starts_with("hull_hook.PreCompactContext:")
                    || text.starts_with("hull_hook.UserPromptSubmitComplete:"))
        }),
        Role::User => false,
    }
}
