use crate::{ContentHash, EffectId, RunContext, Timestamp, ToolCall};
use serde::{Deserialize, Serialize};

/// Untrusted tool invocation data. It is not an authorization capability.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpCall {
    pub context: RunContext,
    pub effect_id: EffectId,
    pub call: ToolCall,
    pub catalog_revision: ContentHash,
    pub schema_hash: ContentHash,
    pub deadline: Timestamp,
}

impl McpCall {
    #[must_use]
    pub const fn new(
        context: RunContext,
        effect_id: EffectId,
        call: ToolCall,
        catalog_revision: ContentHash,
        schema_hash: ContentHash,
        deadline: Timestamp,
    ) -> Self {
        Self {
            context,
            effect_id,
            call,
            catalog_revision,
            schema_hash,
            deadline,
        }
    }
}
