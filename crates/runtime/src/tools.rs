use hull_core::{AttemptId, EffectId, ProjectId, RunContext, ToolCall, ToolOutcome, ToolSchema};
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

/// Boxed future for an immutable Runtime-owned tool implementation.
pub type ToolFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ToolOutcome, ToolFailure>> + Send + 'a>>;

/// Safe tool execution failure. Runtime deliberately maps it to a generic persisted error.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("tool execution failed")]
pub struct ToolFailure;

/// The durable identities and scope for one authorized tool invocation.
#[derive(Clone, Debug)]
pub struct ToolExecutionContext {
    pub run: RunContext,
    pub attempt: AttemptId,
    pub effect: EffectId,
}

/// An implementation that may be called only after Runtime has committed dispatch admission.
pub trait RuntimeTool: Send + Sync {
    fn schema(&self) -> &ToolSchema;

    fn invoke<'a>(
        &'a self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'a>;
}

/// Host-configured tool implementation. The Runtime retains sole control of dispatch ordering.
#[derive(Clone)]
pub struct ToolRegistration {
    pub(crate) backend: ToolBackend,
    schema: ToolSchema,
}

#[derive(Clone)]
pub(crate) enum ToolBackend {
    Host(Arc<dyn RuntimeTool>),
    ProjectFileRead { project: ProjectId, root: PathBuf },
    ProjectFileWrite { project: ProjectId, root: PathBuf },
}

impl ToolRegistration {
    #[must_use]
    pub fn new(tool: Arc<dyn RuntimeTool>) -> Self {
        let schema = tool.schema().clone();
        Self {
            backend: ToolBackend::Host(tool),
            schema,
        }
    }

    /// Registers a read-only file tool bound to one project root.
    #[must_use]
    pub fn project_file_read(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.read_file",
            serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
                "additionalProperties": false
            }),
        );
        Self {
            backend: ToolBackend::ProjectFileRead {
                project,
                root: root.into(),
            },
            schema,
        }
    }

    /// Registers a staged-write tool bound to one project root.
    #[must_use]
    pub fn project_file_write(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.write_file",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                    "expected_hash": {"type": ["string", "null"]}
                },
                "required": ["path", "content", "expected_hash"],
                "additionalProperties": false
            }),
        );
        Self {
            backend: ToolBackend::ProjectFileWrite {
                project,
                root: root.into(),
            },
            schema,
        }
    }

    #[must_use]
    pub fn schema(&self) -> &ToolSchema {
        &self.schema
    }
}

fn schema(name: &str, schema: serde_json::Value) -> ToolSchema {
    let schema_hash = hull_core::ContentHash::sha256(
        &serde_json::to_vec(&schema).expect("JSON schema serialization is infallible"),
    );
    ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema,
        schema_hash,
    }
}
