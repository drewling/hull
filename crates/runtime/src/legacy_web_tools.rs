use hull_core::{
    ContentBlock, EffectId, Message, MessageId, Role, ToolCall, ToolCallId, ToolOutcome, ToolResult,
};
use std::collections::HashSet;

pub(crate) fn is_legacy_web_tool(name: &str) -> bool {
    matches!(name, "web_search" | "web_fetch")
}

pub(crate) fn unresolved_calls(messages: &[Message]) -> Vec<ToolCall> {
    let completed = messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.call_id()),
            _ => None,
        })
        .collect::<HashSet<ToolCallId>>();

    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call)
                if is_legacy_web_tool(call.name()) && !completed.contains(&call.id()) =>
            {
                Some(call.clone())
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn without_unresolved_calls(messages: &[Message], calls: &[ToolCall]) -> Vec<Message> {
    let unresolved_ids = calls
        .iter()
        .map(ToolCall::id)
        .collect::<HashSet<ToolCallId>>();

    messages
        .iter()
        .filter_map(|message| {
            let content = message
                .content()
                .iter()
                .filter(|block| {
                    !matches!(block, ContentBlock::ToolCall(call) if unresolved_ids.contains(&call.id()))
                })
                .cloned()
                .collect::<Vec<_>>();
            if content.len() == message.content().len() {
                Some(message.clone())
            } else if content.is_empty() {
                None
            } else {
                Some(Message::new(message.id(), message.role(), content))
            }
        })
        .collect()
}

pub(crate) fn unavailable_result(call: &ToolCall) -> ToolResult {
    ToolResult::new(
        call.id(),
        EffectId::new(),
        ToolOutcome::Error {
            code: "tool_unavailable".to_owned(),
            message: format!(
                "The {} tool is unavailable in this version. This call was not executed.",
                call.name()
            ),
        },
    )
}

pub(crate) fn uncertain_notice(calls: &[ToolCall]) -> Option<Message> {
    if calls.is_empty() {
        return None;
    }
    let mut names = calls.iter().map(ToolCall::name).collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    let names = names.join(", ");
    Some(Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: format!(
                "An earlier {names} call was interrupted. Its outcome may be unknown, so it was omitted from replay to avoid duplicating a possibly completed request."
            ),
        }],
    ))
}

#[cfg(test)]
mod tests {
    use super::{uncertain_notice, unresolved_calls, without_unresolved_calls};
    use hull_core::{ContentBlock, Message, MessageId, Role, ToolCall, ToolOutcome, ToolResult};

    #[test]
    fn unresolved_legacy_calls_exclude_completed_and_unrelated_calls() {
        let completed = ToolCall::new(
            hull_core::ToolCallId::new(),
            "web_search",
            serde_json::json!({"query": "previous"}),
        )
        .unwrap();
        let interrupted = ToolCall::new(
            hull_core::ToolCallId::new(),
            "web_fetch",
            serde_json::json!({"url": "https://example.test/"}),
        )
        .unwrap();
        let other = ToolCall::new(
            hull_core::ToolCallId::new(),
            "project.read_file",
            serde_json::json!({"path": "src/main.rs"}),
        )
        .unwrap();
        let history = vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![
                    ContentBlock::ToolCall(completed.clone()),
                    ContentBlock::ToolCall(interrupted.clone()),
                    ContentBlock::ToolCall(other),
                ],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    completed.id(),
                    hull_core::EffectId::new(),
                    ToolOutcome::Error {
                        code: "provider_unavailable".to_owned(),
                        message: "completed earlier".to_owned(),
                    },
                ))],
            ),
        ];

        let unresolved = unresolved_calls(&history);
        assert_eq!(unresolved, vec![interrupted.clone()]);
        let projected = without_unresolved_calls(&history, &unresolved);
        assert!(projected.iter().flat_map(Message::content).all(|block| {
            !matches!(block, ContentBlock::ToolCall(call) if call.id() == interrupted.id())
        }));
        assert!(history.iter().flat_map(Message::content).any(
            |block| matches!(block, ContentBlock::ToolCall(call) if call.id() == interrupted.id())
        ));

        let notice = uncertain_notice(&unresolved).unwrap();
        assert_eq!(notice.role(), Role::System);
        let [ContentBlock::Text { text }] = notice.content() else {
            panic!("compatibility notice must be plain system context");
        };
        assert!(text.contains("outcome may be unknown"));
        assert!(text.contains("omitted from replay"));
        assert!(!text.contains("https://example.test/"));
    }

    #[test]
    fn uncertain_notice_sorts_unique_tool_names() {
        let web_search = ToolCall::new(
            hull_core::ToolCallId::new(),
            "web_search",
            serde_json::json!({"query": "search"}),
        )
        .unwrap();
        let web_fetch = ToolCall::new(
            hull_core::ToolCallId::new(),
            "web_fetch",
            serde_json::json!({"url": "https://example.test/"}),
        )
        .unwrap();

        let notice = uncertain_notice(&[web_search.clone(), web_fetch, web_search]).unwrap();
        let [ContentBlock::Text { text }] = notice.content() else {
            panic!("compatibility notice must be plain system context");
        };
        assert!(text.starts_with("An earlier web_fetch, web_search call was interrupted."));
    }
}
