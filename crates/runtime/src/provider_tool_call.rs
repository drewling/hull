use hull_core::{ProviderCallId, ToolCall, ToolCallId};

pub(crate) fn from_provider_event(
    id: ToolCallId,
    name: String,
    arguments: serde_json::Value,
    provider_call_id: ProviderCallId,
) -> Result<ToolCall, hull_core::InvalidToolName> {
    ToolCall::new(id, name, arguments).map(|call| call.with_provider_call_id(provider_call_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_tool_call_keeps_the_native_call_identity() {
        let provider_call_id =
            ProviderCallId::new("provider-call").expect("valid provider call id");
        let arguments = serde_json::json!({"path": "notes.md"});

        let call = from_provider_event(
            ToolCallId::new(),
            "project.read_file".to_owned(),
            arguments.clone(),
            provider_call_id.clone(),
        )
        .expect("valid provider tool call");

        assert_eq!(call.name(), "project.read_file");
        assert_eq!(call.arguments(), &arguments);
        assert_eq!(call.provider_call_id(), Some(&provider_call_id));
    }

    #[test]
    fn provider_tool_call_rejects_blank_names_without_panicking() {
        let result = from_provider_event(
            ToolCallId::new(),
            " \t ".to_owned(),
            serde_json::json!({}),
            ProviderCallId::new("provider-call").expect("valid provider call id"),
        );

        assert!(result.is_err());
    }
}
