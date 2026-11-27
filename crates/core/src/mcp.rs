use crate::{ContentHash, RunContext, Timestamp, ToolCall};
use serde::{Deserialize, Serialize};

/// Untrusted tool invocation data. It is not an authorization capability.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpCall {
    pub context: RunContext,
    #[serde(skip)]
    host_mcp_project: Option<crate::ProjectId>,
    pub call: ToolCall,
    pub catalog_revision: ContentHash,
    pub schema_hash: ContentHash,
    pub deadline: Timestamp,
}

impl McpCall {
    #[must_use]
    pub const fn new(
        context: RunContext,
        call: ToolCall,
        catalog_revision: ContentHash,
        schema_hash: ContentHash,
        deadline: Timestamp,
    ) -> Self {
        Self {
            context,
            host_mcp_project: None,
            call,
            catalog_revision,
            schema_hash,
            deadline,
        }
    }

    /// Carries Runtime's admitted scope without changing the run's ownership target.
    #[must_use]
    pub fn with_host_mcp_project(mut self, project: crate::ProjectId) -> Self {
        self.host_mcp_project = Some(project);
        self
    }

    #[must_use]
    pub fn project(&self) -> Option<crate::ProjectId> {
        self.context.project().or(self.host_mcp_project)
    }
}
