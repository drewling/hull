use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::{Runtime, RuntimeError};
use crate::{project_list_dir, project_search};
use hull_core::{ProjectId, ProjectRelativePath, ToolCall, ToolSchema};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) struct ProjectGrep {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectGrep {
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
            let Self { project, root, .. } = self;
            validate_search_arguments(self.name(), &call)?;
            Ok(project_search::grep(*project, root.clone(), context, &call, cancellation).await)
        })
    }
}

pub(super) struct ProjectGlob {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectGlob {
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
            let Self { project, root, .. } = self;
            validate_search_arguments(self.name(), &call)?;
            Ok(project_search::glob(*project, root.clone(), context, &call, cancellation).await)
        })
    }
}

pub(super) struct ProjectListDir {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectListDir {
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
            let Self { project, root, .. } = self;
            validate_search_arguments(self.name(), &call)?;
            Ok(
                project_list_dir::list_dir(*project, root.clone(), context, &call, cancellation)
                    .await,
            )
        })
    }
}

fn validate_search_arguments(name: &str, call: &ToolCall) -> Result<(), RuntimeError> {
    let arguments = call.arguments();
    let path_valid = arguments.get("path").is_none_or(|path| {
        path.as_str().is_some_and(|path| {
            path.is_empty() || path == "." || ProjectRelativePath::new(path).is_ok()
        })
    });
    let safe_pattern = |field: &str| {
        arguments
            .get(field)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|pattern| {
                !pattern.is_empty()
                    && !Path::new(pattern).is_absolute()
                    && !pattern.split('/').any(|component| component == "..")
                    && pattern.len() <= 1024
            })
    };
    let integer_in = |field: &str, minimum: u64, maximum: u64| {
        arguments.get(field).is_none_or(|value| {
            value
                .as_u64()
                .is_some_and(|number| (minimum..=maximum).contains(&number))
        })
    };
    let valid = match name {
        "project.grep" => {
            safe_pattern("pattern")
                && arguments.get("glob").is_none_or(|_| safe_pattern("glob"))
                && integer_in("context", 0, 10)
                && integer_in("head_limit", 1, 250)
        }
        "project.glob" => safe_pattern("pattern") && integer_in("head_limit", 1, 250),
        "project.list_dir" => integer_in("depth", 1, 5) && integer_in("max_entries", 1, 500),
        _ => false,
    };
    if path_valid && valid {
        Ok(())
    } else {
        Err(RuntimeError::InvalidToolArguments)
    }
}

impl ToolRegistration {
    /// Registers ripgrep-backed project content search.
    #[must_use]
    pub fn project_grep(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.grep",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string"},
                    "glob": {"type": "string"},
                    "case_insensitive": {"type": "boolean"},
                    "context": {"type": "integer"},
                    "output_mode": {"type": "string", "enum": ["files_with_matches", "content", "count"]},
                    "head_limit": {"type": "integer", "description": "Maximum results to return. Increase this value when the response reports omitted results."}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectGrep {
            schema,
            project,
            root: root.into(),
        }))
    }
}

impl ToolRegistration {
    /// Registers newest-first project path globbing.
    #[must_use]
    pub fn project_glob(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.glob",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string"},
                    "head_limit": {"type": "integer", "description": "Maximum results to return. Increase this value when the response reports omitted results."}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectGlob {
            schema,
            project,
            root: root.into(),
        }))
    }
}

impl ToolRegistration {
    /// Registers an ignore-aware project directory tree.
    #[must_use]
    pub fn project_list_dir(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.list_dir",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "depth": {"type": "integer"},
                    "max_entries": {"type": "integer", "description": "Maximum entries to return. Increase this value when the response reports omitted entries."}
                },
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectListDir {
            schema,
            project,
            root: root.into(),
        }))
    }
}
