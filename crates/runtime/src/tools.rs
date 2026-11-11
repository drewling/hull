mod files;
mod instructions;
mod planning;
mod process;
mod routine_tools;
mod search;
mod skill;
mod team;
use crate::{Runtime, RuntimeError};
use hull_core::{AttemptId, ProjectId, RunContext, ToolCall, ToolOutcome, ToolSchema};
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

pub(crate) mod host;
mod mcp;
pub(crate) mod messaging;
pub(crate) mod routine;
pub(crate) mod work_outcome;

pub use mcp::{McpServerFailure, McpServerRegistration, McpTransportConfig};
pub(crate) use mcp::{close_logged, connect_mcp_servers};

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
        ToolRegistration::project_shell(project),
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
    tools.push(ToolRegistration::project_rename_seat(project));
    tools.push(ToolRegistration::project_set_seat_pod(project));
    tools.push(ToolRegistration::project_send_message(project));
    tools.push(ToolRegistration::project_complete_work(project));
    tools.push(ToolRegistration::project_cancel_work(project));
    tools.push(ToolRegistration::project_list_seats(project));
    tools.push(ToolRegistration::project_list_active_work(project));
    tools.push(ToolRegistration::project_read_task_result(project));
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
    Pin<Box<dyn Future<Output = Result<ToolOutcome, crate::RuntimeError>> + Send + 'a>>;

pub(crate) fn tool_error(code: &str, message: impl Into<String>) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.into(),
    }
}

/// Project tools run only for project runs; the Hull lead has no project tools.
pub(crate) fn project_of(context: &RunContext) -> Result<ProjectId, crate::RuntimeError> {
    context.project().ok_or(crate::RuntimeError::Store(
        hull_store::StoreError::ProjectNotFound,
    ))
}

pub(crate) fn no_project() -> ToolOutcome {
    tool_error("project_required", "This tool needs a project run.")
}

/// A host-supplied process registration was not safe to admit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("bounded process registration is invalid")]
pub struct ToolRegistrationError;

/// The durable identities and scope for one authorized tool invocation.
#[derive(Clone, Debug)]
pub struct ToolExecutionContext {
    pub run: RunContext,
    pub attempt: AttemptId,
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

/// Authorization checked by Runtime before hooks or tool execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolScope {
    Host,
    Project(ProjectId),
    ProjectLead(ProjectId),
}

/// One admitted invocation. Runtime owns hook ordering and transcript persistence.
pub struct ToolInvocation {
    pub context: ToolExecutionContext,
    pub call: ToolCall,
    pub cancellation: CancellationToken,
    pub tool_round: u64,
    pub native_search: Option<NativeSearchContext>,
}

/// One tool implementation, including its authority and execution.
pub trait RuntimeTool: Send + Sync {
    fn name(&self) -> &str {
        &self.schema().name
    }
    fn schema(&self) -> &ToolSchema;
    fn scope(&self) -> ToolScope {
        ToolScope::Host
    }
    fn execute<'a>(
        &'a self,
        runtime: &'a crate::Runtime,
        invocation: ToolInvocation,
    ) -> ToolFuture<'a>;
    fn skill_roots(&self) -> Option<(Option<&Path>, Option<&Path>)> {
        None
    }
}

#[derive(Clone)]
pub struct ToolRegistration {
    pub(crate) tool: Arc<dyn RuntimeTool>,
    pub(crate) is_mcp: bool,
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
        match self.tool.scope() {
            ToolScope::Host => None,
            ToolScope::Project(project) | ToolScope::ProjectLead(project) => Some(project),
        }
    }

    #[must_use]
    pub fn new(tool: Arc<dyn RuntimeTool>) -> Self {
        Self {
            tool,
            is_mcp: false,
        }
    }

    #[must_use]
    pub fn schema(&self) -> &ToolSchema {
        self.tool.schema()
    }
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

impl Runtime {
    pub(super) async fn find_tool(
        &self,
        context: &RunContext,
        name: &str,
    ) -> Result<ToolRegistration, RuntimeError> {
        let Some(project) = context.project() else {
            return crate::tools::host::registration(name).ok_or(RuntimeError::UnknownTool);
        };
        let registration = self
            .inner
            .project_host_contexts
            .read()
            .ok()
            .and_then(|contexts| {
                contexts
                    .get(&project)
                    .and_then(|context| context.tools.get(name).cloned())
            })
            .or_else(|| {
                self.inner
                    .tools
                    .get(&(Some(project), name.to_owned()))
                    .cloned()
            })
            .or_else(|| self.inner.tools.get(&(None, name.to_owned())).cloned());
        if let Some(registration) = registration {
            return Ok(registration);
        }
        if name == "skill"
            && let Some(registration) = self.project_skill_registration(project).await
        {
            return Ok(registration);
        }
        self.inner
            .tools
            .iter()
            .find(|((_, tool_name), _)| tool_name == name)
            .map(|(_, tool)| tool.clone())
            .or_else(|| {
                self.inner
                    .project_host_contexts
                    .read()
                    .ok()
                    .and_then(|contexts| {
                        contexts
                            .values()
                            .find_map(|context| context.tools.get(name).cloned())
                    })
            })
            .ok_or(RuntimeError::UnknownTool)
    }
}
