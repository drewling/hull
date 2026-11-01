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
    




}
