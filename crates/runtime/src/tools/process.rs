use super::{
    MAX_PROCESS_OUTPUT_BYTES, ProcessLimits, RuntimeTool, ToolFuture, ToolInvocation,
    ToolRegistration, ToolRegistrationError, ToolScope, schema,
};
use crate::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use crate::project_shell::validate_project_shell_arguments;
use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, RunContext, ToolCall, ToolSchema};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(super) struct ProjectShell {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectShell {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::Project(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                context: tool_execution_context,
                call,
                cancellation,
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            Ok({
                validate_project_shell_arguments(call.arguments())?;
                let root = runtime.project_shell_root(context, &call).await?;
                runtime
                    .execute_project_shell(root, context, &call, cancellation)
                    .await
            })
        })
    }
}

pub(super) struct BoundedProcess {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
    pub(super) executable: PathBuf,
    pub(super) fixed_args: Arc<[String]>,
    pub(super) timeout: Duration,
    pub(super) max_input_bytes: usize,
    pub(super) max_output_bytes: usize,
}

impl RuntimeTool for BoundedProcess {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::Project(self.project)
    }
    fn execute<'a>(&'a self, _runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                context: tool_execution_context,
                call,
                cancellation,
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self {
                project,
                root,
                executable,
                fixed_args,
                timeout,
                max_input_bytes,
                max_output_bytes,
                ..
            } = self;
            if call.arguments()["input"]
                .as_str()
                .is_none_or(|input| input.len() > *max_input_bytes)
            {
                return Err(RuntimeError::InvalidToolArguments);
            }
            Ok(run_bounded_process_with_output(
                ProcessRunConfig {
                    project: *project,
                    root: root.clone(),
                    executable: executable.clone(),
                    fixed_args: fixed_args.clone(),
                    stdin_data: Some(
                        call.arguments()["input"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                    timeout: Some(*timeout),
                    environment: Vec::new(),
                    max_input_bytes: *max_input_bytes,
                    max_output_bytes: *max_output_bytes,
                    capture_error_output: false,
                },
                context,
                cancellation,
                None,
            )
            .await)
        })
    }
}

impl Runtime {
    async fn project_shell_root(
        &self,
        context: &RunContext,
        call: &ToolCall,
    ) -> Result<Option<PathBuf>, RuntimeError> {
        Ok(
            if matches!(
                call.arguments()
                    .get("action")
                    .and_then(serde_json::Value::as_str),
                None | Some("run" | "start")
            ) {
                let project = super::project_of(context)?;
                let roster = self.project_roster(project, 1).await?;
                let root = roster.project.root;
                let root = self
                    .blocking_call(move || {
                        let root = std::fs::canonicalize(root)
                            .map_err(|_| RuntimeError::InvalidProjectRoot)?;
                        if !root.is_dir() {
                            return Err(RuntimeError::InvalidProjectRoot);
                        }
                        Ok(root)
                    })
                    .await?;
                let working_directory = self
                    .resolved_seat_working_directory(project, context.owner, Some(root.as_path()))
                    .await?;
                Some(working_directory.unwrap_or(root))
            } else {
                None
            },
        )
    }
}

impl ToolRegistration {
    /// Registers a shell that runs commands from the active project's root.
    ///
    /// Calls may set a positive `timeout_seconds` deadline. If omitted, the command runs until
    /// completion or cancellation. Explicit deadlines have no Hull-defined 24-hour maximum and
    /// must fit the platform timer range.
    ///
    /// Runtime resolves the root from the current project when the tool is invoked. A `start`
    /// returns its task ID immediately and may report `queued` while active process capacity is
    /// occupied. Use that ID with `read` or `cancel`; queued tasks start when capacity is available.
    /// The shell command is provided by the model and is not subject to the fixed-executable
    /// argument restrictions of [`Self::bounded_process`].
    #[must_use]
    pub fn project_shell(project: ProjectId) -> Self {
        let schema = schema(
            "shell",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["run", "start", "read", "cancel"],
                        "description": "start returns a task_id immediately and may report queued while active process capacity is occupied. Use that task_id with read or cancel."
                    },
                    "command": {"type": "string"},
                    "timeout_seconds": {
                        "type": "integer",
                        "description": "Optional positive whole-command deadline in seconds. Omit to run until completion or cancellation. No Hull-defined upper cap; platform timer range applies."
                    },
                    "task_id": {
                        "type": "string",
                        "description": "Use the task_id returned by start with read or cancel, including while its status is queued."
                    },
                    "after_offset": {"type": "integer"},
                    "max_bytes": {"type": "integer"}
                },
                "required": [],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectShell { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers one explicitly host-authorized command with fixed arguments.
    ///
    /// The model supplies only bounded stdin data. It cannot select an executable, add
    /// arguments, alter environment variables, or choose a working directory. Runtime enforces
    /// the selected stdin limit and fixed arguments, and enforces the registration's timeout and
    /// output bound. On Unix, Runtime kills the owned process group and bounds the final output
    /// drain. A descendant that calls `setsid` and escapes that group may outlive the timeout.
    /// Runtime reports a timeout as an error rather than as success.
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
        let fixed_args_bytes = fixed_args
            .iter()
            .try_fold(0usize, |total, arg| total.checked_add(arg.len()));
        let root = std::fs::canonicalize(root.into()).map_err(|_| ToolRegistrationError)?;
        if !root.is_dir()
            || !valid_tool_name(tool_name)
            || limits.timeout.is_zero()
            || tokio::time::Instant::now()
                .checked_add(limits.timeout)
                .is_none()
            || limits.max_input_bytes == 0
            || limits.max_output_bytes == 0
            || limits.max_output_bytes > MAX_PROCESS_OUTPUT_BYTES
            || fixed_args.len() > limits.max_fixed_args_count
            || fixed_args_bytes.is_none_or(|bytes| bytes > limits.max_fixed_args_bytes)
            || fixed_args.iter().any(|arg| arg.contains('\0'))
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
        Ok(Self::new(Arc::new(BoundedProcess {
            schema,
            project,
            root,
            executable,
            fixed_args: fixed_args
                .into_iter()
                .map(|arg| String::from(arg.into_boxed_str()))
                .collect::<Vec<_>>()
                .into(),
            timeout: limits.timeout,
            max_input_bytes: limits.max_input_bytes,
            max_output_bytes: limits.max_output_bytes,
        })))
    }
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}
