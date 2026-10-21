use hull_core::{AttemptId, EffectId, ProjectId, RunContext, ToolCall, ToolOutcome, ToolSchema};
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

/// Boxed future for an immutable Runtime-owned tool implementation.
pub type ToolFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ToolOutcome, ToolFailure>> + Send + 'a>>;

/// Safe tool execution failure. Runtime deliberately maps it to a generic persisted error.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("tool execution failed")]
pub struct ToolFailure;

/// A host-supplied process registration was not safe to admit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("bounded process registration is invalid")]
pub struct ToolRegistrationError;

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

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_>;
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
    ProjectFileRead {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectFileWrite {
        project: ProjectId,
        root: PathBuf,
    },
    BoundedProcess {
        project: ProjectId,
        root: PathBuf,
        executable: PathBuf,
        fixed_args: Vec<String>,
        timeout: Duration,
        max_input_bytes: usize,
        max_output_bytes: usize,
    },
}

const MAX_PROCESS_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PROCESS_INPUT_BYTES: usize = 64 * 1024;
const MAX_PROCESS_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_PROCESS_ARGUMENT_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessLimits {
    pub timeout: Duration,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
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

    /// Registers one explicitly host-authorized command with fixed arguments.
    ///
    /// The model supplies only bounded stdin data. It cannot select an executable, add
    /// arguments, alter environment variables, or choose a working directory. `timeout` and
    /// byte limits are additionally capped by Runtime hard limits.
    ///
    /// # Errors
    ///
    /// Returns an error when the executable, project root, tool name, arguments, or resource
    /// limits do not satisfy the bounded-process registration policy.
    pub fn bounded_process(
        project: ProjectId,
        root: impl Into<PathBuf>,
        tool_name: &str,
        executable: impl Into<PathBuf>,
        fixed_args: Vec<String>,
        limits: ProcessLimits,
    ) -> Result<Self, ToolRegistrationError> {
        let root = std::fs::canonicalize(root.into()).map_err(|_| ToolRegistrationError)?;
        if !root.is_dir()
            || !valid_tool_name(tool_name)
            || limits.timeout.is_zero()
            || limits.timeout > MAX_PROCESS_TIMEOUT
            || limits.max_input_bytes == 0
            || limits.max_input_bytes > MAX_PROCESS_INPUT_BYTES
            || limits.max_output_bytes == 0
            || limits.max_output_bytes > MAX_PROCESS_OUTPUT_BYTES
            || fixed_args.iter().any(|arg| arg.contains('\0'))
            || fixed_args.iter().map(String::len).sum::<usize>() > MAX_PROCESS_ARGUMENT_BYTES
        {
            return Err(ToolRegistrationError);
        }
        let executable =
            std::fs::canonicalize(executable.into()).map_err(|_| ToolRegistrationError)?;
        if !executable.is_file() {
            return Err(ToolRegistrationError);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(&executable)
                .map_err(|_| ToolRegistrationError)?
                .permissions()
                .mode()
                & 0o111
                == 0
            {
                return Err(ToolRegistrationError);
            }
        }
        let schema = schema(
            tool_name,
            serde_json::json!({
                "type": "object",
                "properties": {"input": {"type": "string"}},
                "required": ["input"],
                "additionalProperties": false
            }),
        );
        Ok(Self {
            backend: ToolBackend::BoundedProcess {
                project,
                root,
                executable,
                fixed_args,
                timeout: limits.timeout,
                max_input_bytes: limits.max_input_bytes,
                max_output_bytes: limits.max_output_bytes,
            },
            schema,
        })
    }

    #[must_use]
    pub fn schema(&self) -> &ToolSchema {
        &self.schema
    }
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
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
