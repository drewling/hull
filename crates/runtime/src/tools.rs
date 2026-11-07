use hull_core::{
    AttemptId, ContentHash, EffectId, ProjectId, RunContext, ToolCall, ToolOutcome, ToolSchema,
};
use hull_mcp::{McpSession, SessionKey, StdioServer, TransportIdentity};
use hull_providers::{Provider, ProviderError, ProviderSearchResult, Route};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub(crate) mod delegation;
pub(crate) mod handoff;
mod project;
pub(crate) mod routine;
pub(crate) mod work_outcome;

/// Builds the host-authorized tool set shared by app and CLI Runtime instances.
///
/// Project tools are bound to the supplied project root. `data_dir` remains in the signature for
/// host API compatibility.
#[must_use]
pub fn host_tool_registrations(
    project: ProjectId,
    project_root: &Path,
    data_dir: &Path,
) -> Vec<ToolRegistration> {
    host_tool_registrations_with_user_root(
        project,
        project_root,
        data_dir,
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

pub(crate) fn host_tool_registrations_with_user_root(
    project: ProjectId,
    project_root: &Path,
    data_dir: &Path,
    user_root: Option<PathBuf>,
) -> Vec<ToolRegistration> {
    let mut tools = vec![
        ToolRegistration::project_shell(),
        ToolRegistration::project_file_read(project, project_root),
        ToolRegistration::project_file_write(project, project_root),
        ToolRegistration::project_set_working_directory(project, project_root),
        crate::web_search::registration(data_dir),
        ToolRegistration::project_edit(project, project_root),
        ToolRegistration::project_grep(project, project_root),
        ToolRegistration::project_glob(project, project_root),
        ToolRegistration::project_list_dir(project, project_root),
        ToolRegistration::project_apply_patch(project, project_root),
    ];
    tools.push(ToolRegistration::skill_for_project(
        project,
        project_root,
        user_root,
    ));
    tools.push(crate::web_fetch::registration());
    tools.push(ToolRegistration::project_create_pod(project));
    tools.push(ToolRegistration::project_create_seat(project));
    tools.push(ToolRegistration::project_rename_pod(project));
    tools.push(ToolRegistration::project_set_seat_pod(project));
    tools.push(ToolRegistration::project_delegate_work(project));
    tools.push(ToolRegistration::project_handoff_work(project));
    tools.push(ToolRegistration::project_complete_work(project));
    tools.push(ToolRegistration::project_cancel_work(project));
    tools.push(ToolRegistration::project_list_seats(project));
    tools.push(ToolRegistration::project_list_missions(project));
    tools.push(ToolRegistration::project_create_mission(project));
    tools.push(ToolRegistration::project_create_slice(project));
    tools.push(ToolRegistration::project_read_seat_plan(project));
    tools.push(ToolRegistration::project_create_routine(project));
    tools.push(ToolRegistration::project_create_own_routine(project));
    tools.push(ToolRegistration::project_list_own_routines(project));
    tools.push(ToolRegistration::project_cancel_own_routine(project));
    tools.push(ToolRegistration::project_update_lead_seat_instructions(
        project,
        project_root,
    ));
    tools
}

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

/// A connection registration failed before the Runtime could admit any tool calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("MCP server registration is invalid")]
pub struct McpRegistrationError;

/// The durable identities and scope for one authorized tool invocation.
#[derive(Clone, Debug)]
pub struct ToolExecutionContext {
    pub run: RunContext,
    pub attempt: AttemptId,
    pub effect: EffectId,
}

/// Route-scoped, one-shot search capability. It exposes no provider credentials or general API.
#[derive(Clone)]
pub struct NativeSearchContext {
    provider: Arc<dyn Provider>,
    route: Route,
    provider_label: &'static str,
    used: Arc<AtomicBool>,
}

impl NativeSearchContext {
    pub(crate) fn new(provider: Arc<dyn Provider>, route: Route) -> Option<Self> {
        let provider_label = provider.native_web_search_provider(&route)?;
        Some(Self {
            provider,
            route,
            provider_label,
            used: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Stable attribution for the active provider's native search service.
    #[must_use]
    pub const fn provider_label(&self) -> &'static str {
        self.provider_label
    }

    /// Runs at most one search, with the same query and result bounds as `web_search`.
    ///
    /// # Errors
    ///
    /// Returns the provider's bounded search error, including cancellation, unsupported capability,
    /// invalid input, rate limiting, or an unavailable provider service.
    pub async fn search(
        &self,
        query: &str,
        max_results: usize,
        cancellation: CancellationToken,
    ) -> Result<Vec<ProviderSearchResult>, ProviderError> {
        if query.trim().is_empty()
            || query.len() > 512
            || !(1..=20).contains(&max_results)
            || self.used.swap(true, Ordering::AcqRel)
        {
            return Err(ProviderError::InvalidRequest);
        }
        if cancellation.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let mut results = self
            .provider
            .native_web_search(&self.route, query, max_results, cancellation)
            .await?;
        results.truncate(max_results);
        Ok(results)
    }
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

    /// Invokes a host tool with its selected native-search capability, if any.
    fn invoke_with_native_search(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
        _native_search: Option<NativeSearchContext>,
    ) -> ToolFuture<'_> {
        self.invoke(context, call, cancellation)
    }
}

/// Host-configured tool implementation. The Runtime retains sole control of dispatch ordering.
#[derive(Clone)]
pub struct ToolRegistration {
    pub(crate) backend: ToolBackend,
    schema: ToolSchema,
}

/// Transport configuration for one Runtime-owned MCP session.
///
/// HTTP bearer values and stdio environment values are deliberately not formatted or logged.
pub enum McpTransportConfig {
    Stdio(StdioServer),
    StreamableHttp {
        endpoint: String,
        bearer_token: Option<String>,
    },
}

/// Project-scoped MCP server configuration consumed by `Runtime::new_with_mcp_servers`.
///
/// The Runtime owns the resulting session and never returns its handle to the caller.
pub struct McpServerRegistration {
    pub(crate) key: SessionKey,
    pub(crate) transport: McpTransportConfig,
}

impl McpServerRegistration {
    /// Register a stdio server with explicit project, root, and auth-profile identities.
    ///
    /// # Errors
    /// Returns [`McpRegistrationError`] when the project root cannot be canonicalized.
    pub fn stdio(
        project: ProjectId,
        root: impl AsRef<std::path::Path>,
        server: StdioServer,
        credential_reference: ContentHash,
        credential_revision: ContentHash,
        authorization_context: ContentHash,
    ) -> Result<Self, McpRegistrationError> {
        let endpoint = TransportIdentity::stdio(&server);
        let key = SessionKey::new(
            project,
            root,
            endpoint,
            credential_reference,
            credential_revision,
            authorization_context,
        )
        .map_err(|_| McpRegistrationError)?;
        Ok(Self {
            key,
            transport: McpTransportConfig::Stdio(server),
        })
    }

    /// Register a Streamable HTTP server with explicit project and auth-profile identities.
    ///
    /// # Errors
    /// Returns [`McpRegistrationError`] when the project root cannot be canonicalized.
    pub fn streamable_http(
        project: ProjectId,
        root: impl AsRef<std::path::Path>,
        endpoint: String,
        bearer_token: Option<String>,
        credential_reference: ContentHash,
        credential_revision: ContentHash,
        authorization_context: ContentHash,
    ) -> Result<Self, McpRegistrationError> {
        let identity = TransportIdentity::streamable_http(&endpoint);
        let key = SessionKey::new(
            project,
            root,
            identity,
            credential_reference,
            credential_revision,
            authorization_context,
        )
        .map_err(|_| McpRegistrationError)?;
        Ok(Self {
            key,
            transport: McpTransportConfig::StreamableHttp {
                endpoint,
                bearer_token,
            },
        })
    }
}

#[derive(Clone)]
pub(crate) enum ToolBackend {
    Host(Arc<dyn RuntimeTool>),
    ProjectShell,
    ProjectFileRead {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectFileWrite {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectEdit {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectGrep {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectGlob {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectListDir {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectApplyPatch {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectCreatePod {
        project: ProjectId,
    },
    ProjectCreateSeat {
        project: ProjectId,
    },
    ProjectRenamePod {
        project: ProjectId,
    },
    ProjectSetSeatPod {
        project: ProjectId,
    },
    ProjectUpdateLeadSeatInstructions {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectSetWorkingDirectory {
        project: ProjectId,
        root: PathBuf,
    },
    ProjectDelegateWork {
        project: ProjectId,
    },
    ProjectHandoffWork {
        project: ProjectId,
    },
    ProjectCompleteWork {
        project: ProjectId,
    },
    ProjectCancelWork {
        project: ProjectId,
    },
    ProjectListSeats {
        project: ProjectId,
    },
    ProjectListMissions {
        project: ProjectId,
    },
    ProjectCreateMission {
        project: ProjectId,
    },
    ProjectCreateSlice {
        project: ProjectId,
    },
    ProjectReadSeatPlan {
        project: ProjectId,
    },
    ProjectCreateRoutine {
        project: ProjectId,
    },
    ProjectCreateOwnRoutine {
        project: ProjectId,
    },
    ProjectListOwnRoutines {
        project: ProjectId,
    },
    ProjectCancelOwnRoutine {
        project: ProjectId,
    },
    BoundedProcess {
        project: ProjectId,
        root: PathBuf,
        executable: PathBuf,
        fixed_args: Arc<[String]>,
        timeout: Duration,
        max_input_bytes: usize,
        max_output_bytes: usize,
    },
    Mcp {
        project: ProjectId,
        session: Arc<McpSession>,
        catalog_revision: ContentHash,
    },
    Skill {
        project_root: Option<(ProjectId, PathBuf)>,
        user_root: Option<PathBuf>,
    },
}

impl ToolBackend {
    pub(crate) fn requires_project_lead(&self) -> Option<ProjectId> {
        match self {
            Self::ProjectCreatePod { project }
            | Self::ProjectCreateSeat { project }
            | Self::ProjectRenamePod { project }
            | Self::ProjectSetSeatPod { project }
            | Self::ProjectUpdateLeadSeatInstructions { project, .. }
            | Self::ProjectDelegateWork { project }
            | Self::ProjectListSeats { project }
            | Self::ProjectListMissions { project }
            | Self::ProjectCreateMission { project }
            | Self::ProjectCreateSlice { project }
            | Self::ProjectReadSeatPlan { project }
            | Self::ProjectCreateRoutine { project } => Some(*project),
            _ => None,
        }
    }
}

const MAX_PROCESS_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessLimits {
    pub timeout: Duration,
    /// Maximum stdin bytes accepted for this registered process.
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    /// Maximum aggregate UTF-8 content bytes retained across the fixed arguments.
    pub max_fixed_args_bytes: usize,
    /// Maximum number of fixed arguments retained for this process, including empty arguments.
    pub max_fixed_args_count: usize,
}

impl ToolRegistration {
    pub(crate) fn project_scope(&self) -> Option<ProjectId> {
        match &self.backend {
            ToolBackend::Host(_) | ToolBackend::ProjectShell => None,
            ToolBackend::Skill { project_root, .. } => {
                project_root.as_ref().map(|(project, _)| *project)
            }
            ToolBackend::ProjectFileRead { project, .. }
            | ToolBackend::ProjectFileWrite { project, .. }
            | ToolBackend::ProjectEdit { project, .. }
            | ToolBackend::ProjectGrep { project, .. }
            | ToolBackend::ProjectGlob { project, .. }
            | ToolBackend::ProjectListDir { project, .. }
            | ToolBackend::ProjectApplyPatch { project, .. }
            | ToolBackend::ProjectCreatePod { project }
            | ToolBackend::ProjectCreateSeat { project }
            | ToolBackend::ProjectRenamePod { project }
            | ToolBackend::ProjectSetSeatPod { project }
            | ToolBackend::ProjectUpdateLeadSeatInstructions { project, .. }
            | ToolBackend::ProjectSetWorkingDirectory { project, .. }
            | ToolBackend::ProjectDelegateWork { project }
            | ToolBackend::ProjectHandoffWork { project }
            | ToolBackend::ProjectCompleteWork { project }
            | ToolBackend::ProjectCancelWork { project }
            | ToolBackend::ProjectListSeats { project }
            | ToolBackend::ProjectListMissions { project }
            | ToolBackend::ProjectCreateMission { project }
            | ToolBackend::ProjectCreateSlice { project }
            | ToolBackend::ProjectReadSeatPlan { project }
            | ToolBackend::ProjectCreateRoutine { project }
            | ToolBackend::ProjectCreateOwnRoutine { project }
            | ToolBackend::ProjectListOwnRoutines { project }
            | ToolBackend::ProjectCancelOwnRoutine { project }
            | ToolBackend::BoundedProcess { project, .. }
            | ToolBackend::Mcp { project, .. } => Some(*project),
        }
    }

    #[must_use]
    pub fn new(tool: Arc<dyn RuntimeTool>) -> Self {
        let schema = tool.schema().clone();
        Self {
            backend: ToolBackend::Host(tool),
            schema,
        }
    }

    pub(crate) fn mcp(
        project: ProjectId,
        session: Arc<McpSession>,
        catalog_revision: ContentHash,
        schema: ToolSchema,
    ) -> Self {
        Self {
            backend: ToolBackend::Mcp {
                project,
                session,
                catalog_revision,
            },
            schema,
        }
    }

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
    pub fn project_shell() -> Self {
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
        Self {
            backend: ToolBackend::ProjectShell,
            schema,
        }
    }

    /// Registers an explicit, read-only skill loader for the current project and user roots.
    #[must_use]
    pub fn skill(user_root: impl Into<PathBuf>) -> Self {
        Self::skill_with_roots(None, Some(user_root.into()))
    }

    pub(crate) fn skill_for_project(
        project: ProjectId,
        project_root: &std::path::Path,
        user_root: Option<PathBuf>,
    ) -> Self {
        Self::skill_with_roots(Some((project, project_root.to_path_buf())), user_root)
    }

    fn skill_with_roots(
        project_root: Option<(ProjectId, PathBuf)>,
        user_root: Option<PathBuf>,
    ) -> Self {
        let schema = schema(
            "skill",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Load this skill by its registered name. Omit to list available skills."
                    }
                },
                "additionalProperties": false
            }),
        );
        Self {
            backend: ToolBackend::Skill {
                project_root,
                user_root,
            },
            schema,
        }
    }

    /// Registers one explicitly host-authorized command with fixed arguments.
    ///
    /// The model supplies only bounded stdin data. It cannot select an executable, add
    /// arguments, alter environment variables, or choose a working directory. Runtime enforces
    /// the selected stdin limit and fixed arguments, and enforces the registration's timeout and
    /// output bound. On Unix, Runtime kills the owned process group and bounds the final output
    /// drain. A descendant that calls `setsid` and escapes that group may outlive the timeout.
    /// Runtime reports an uncertain effect rather than treating that execution as successful.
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
        Ok(Self {
            backend: ToolBackend::BoundedProcess {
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
    let schema_json = schema.to_string();
    let schema_hash = hull_core::ContentHash::sha256(schema_json.as_bytes());
    ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema,
        schema_hash,
    }
}

#[cfg(test)]
mod tests {
    use super::{ToolBackend, ToolRegistration};
    use hull_core::ProjectId;
    use std::path::PathBuf;

    #[test]
    fn skill_registration_accepts_default_list_and_optional_name() {
        let registration = ToolRegistration::skill_with_roots(None, None);

        assert_eq!(registration.schema().name, "skill");
        assert_eq!(
            registration.schema().schema["properties"],
            serde_json::json!({
                "name": {
                    "type": "string",
                    "description": "Load this skill by its registered name. Omit to list available skills."
                }
            })
        );
        assert_eq!(registration.schema().schema["additionalProperties"], false);
        for arguments in [
            serde_json::json!({}),
            serde_json::json!({"name": "project-review"}),
        ] {
            assert!(crate::tool_schema::tool_arguments_match(
                &registration.schema().schema,
                &arguments
            ));
        }
    }

    #[test]
    fn lead_instruction_update_is_project_scoped_and_accepts_only_replacement_text() {
        let project = ProjectId::new();
        let registration = ToolRegistration::project_update_lead_seat_instructions(
            project,
            PathBuf::from("/fixture/project"),
        );

        assert_eq!(
            registration.schema().name,
            "project.update_lead_seat_instructions"
        );
        assert_eq!(registration.project_scope(), Some(project));
        assert_eq!(registration.backend.requires_project_lead(), Some(project));
        assert_eq!(
            registration.schema().schema["required"],
            serde_json::json!(["instructions"])
        );
        assert_eq!(registration.schema().schema["additionalProperties"], false);
        assert!(crate::tool_schema::tool_arguments_match(
            &registration.schema().schema,
            &serde_json::json!({"instructions": "replacement"})
        ));
        assert!(!crate::tool_schema::tool_arguments_match(
            &registration.schema().schema,
            &serde_json::json!({"instructions": "replacement", "path": "other.md"})
        ));
    }

    #[test]
    fn project_set_working_directory_requires_a_relative_path_and_current_revision() {
        let project = ProjectId::new();
        let registration = ToolRegistration::project_set_working_directory(
            project,
            PathBuf::from("/fixture/project"),
        );

        assert_eq!(registration.schema().name, "project.set_working_directory");
        assert_eq!(registration.project_scope(), Some(project));
        assert_eq!(registration.backend.requires_project_lead(), None);
        assert_eq!(
            registration.schema().schema["required"],
            serde_json::json!(["path", "expected_revision"])
        );
        assert_eq!(
            registration.schema().schema["properties"]["path"]["type"],
            serde_json::json!(["string", "null"])
        );
        assert_eq!(
            registration.schema().schema["properties"]["expected_revision"]["type"],
            "integer"
        );
        assert!(crate::tool_schema::supported_host_tool_schema(
            &registration.schema().schema
        ));
        assert_eq!(registration.schema().schema["additionalProperties"], false);
    }

    #[test]
    fn project_apply_patch_registration_requires_patch_and_keeps_project_scope() {
        let project = ProjectId::new();
        let root = PathBuf::from("/fixture/project");
        let registration = ToolRegistration::project_apply_patch(project, root.clone());

        assert_eq!(registration.schema().name, "project.apply_patch");
        assert_eq!(
            registration.schema().schema["required"],
            serde_json::json!(["patch"])
        );
        assert_eq!(registration.project_scope(), Some(project));
        assert!(matches!(
            &registration.backend,
            ToolBackend::ProjectApplyPatch {
                project: registered_project,
                root: registered_root
            } if *registered_project == project && registered_root == &root
        ));
    }

    #[test]
    fn project_create_routine_is_project_scoped_and_requires_schedule_details() {
        let project = ProjectId::new();
        let registration = ToolRegistration::project_create_routine(project);

        assert_eq!(registration.schema().name, "project.create_routine");
        assert_eq!(registration.project_scope(), Some(project));
        assert_eq!(
            registration.schema().schema["required"],
            serde_json::json!(["title", "instruction", "target", "schedule_kind"])
        );
        assert_eq!(
            registration.schema().schema["properties"]["schedule_kind"]["enum"],
            serde_json::json!(["one_off", "daily", "weekly"])
        );
        assert_eq!(
            registration.schema().schema["properties"]["weekdays"]["description"],
            "Required for weekly: distinct weekday numbers, Monday=1 through Sunday=7."
        );
        assert_eq!(
            registration.schema().schema["properties"]["time"]["description"],
            "Required for daily and weekly: local 24-hour time in HH:MM form, for example 09:30."
        );
        assert_eq!(
            registration.schema().schema["properties"]["at"]["description"],
            "Required for one_off: an RFC 3339 datetime with an explicit UTC offset, for example 2026-10-29T09:00:00-05:00."
        );
        assert_eq!(registration.schema().schema["additionalProperties"], false);
    }

    #[test]
    fn project_list_seats_is_project_scoped_and_lead_only() {
        let project = ProjectId::new();
        let registration = ToolRegistration::project_list_seats(project);

        assert_eq!(registration.schema().name, "project.list_seats");
        assert_eq!(registration.project_scope(), Some(project));
        assert_eq!(registration.backend.requires_project_lead(), Some(project));
        assert_eq!(registration.schema().schema["additionalProperties"], false);
        assert_eq!(
            registration.schema().schema["properties"]["cursor"]["type"],
            serde_json::json!(["object", "null"])
        );
        assert_eq!(
            registration.schema().schema["properties"]["cursor"]["required"],
            serde_json::json!(["project", "high_water", "created_at", "seat"])
        );
        assert_eq!(
            registration.schema().schema["properties"]["cursor"]["additionalProperties"],
            false
        );
    }

    #[test]
    fn project_read_seat_plan_is_project_scoped_and_lead_only() {
        let project = ProjectId::new();
        let registration = ToolRegistration::project_read_seat_plan(project);

        assert_eq!(registration.schema().name, "project.read_seat_plan");
        assert_eq!(registration.project_scope(), Some(project));
        assert_eq!(registration.backend.requires_project_lead(), Some(project));
        assert_eq!(
            registration.schema().schema["required"],
            serde_json::json!(["seat_id"])
        );
        assert_eq!(registration.schema().schema["additionalProperties"], false);
        assert_eq!(
            registration.schema().schema["properties"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
    }
}
