use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::{Runtime, RuntimeError};
use crate::{
    project_edit,
    project_mutation::{self, ProjectMutationContext},
};
use hull_core::{ContentHash, ProjectId, ProjectRelativePath, ToolCall, ToolOutcome, ToolSchema};
use hull_providers::ProviderError;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct ProjectFileRead {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectFileRead {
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
            let Self { project, root, .. } = self;
            validate_file_arguments(self.name(), &call)?;
            Ok(
                match runtime
                    .project_file_read(*project, root.clone(), context, &call, cancellation)
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(_) => ToolOutcome::Error {
                        code: "file_read_failed".into(),
                        message: "project file could not be read".into(),
                    },
                },
            )
        })
    }
}

pub(super) struct ProjectFileWrite {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectFileWrite {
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
                tool_round,
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, root, .. } = self;
            validate_file_arguments(self.name(), &call)?;
            Ok(runtime
                .project_file_write(
                    *project,
                    root.clone(),
                    &ProjectMutationContext::new(context.clone(), tool_round)
                        .ok_or(RuntimeError::InvalidToolArguments)?,
                    &call,
                    cancellation,
                )
                .await)
        })
    }
}

pub(super) struct ProjectEdit {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectEdit {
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
                tool_round,
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { root, .. } = self;
            validate_file_arguments(self.name(), &call)?;
            Ok(project_edit::edit(
                runtime,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectApplyPatch {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectApplyPatch {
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
                tool_round,
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, root, .. } = self;
            validate_file_arguments(self.name(), &call)?;
            Ok(runtime
                .apply_project_patch(
                    *project,
                    root.clone(),
                    &ProjectMutationContext::new(context.clone(), tool_round)
                        .ok_or(RuntimeError::InvalidToolArguments)?,
                    &call,
                    cancellation,
                )
                .await)
        })
    }
}

impl Runtime {
    async fn project_file_write(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if cancellation.is_cancelled() {
            return ToolOutcome::Cancelled;
        }
        let Ok(path) =
            ProjectRelativePath::new(call.arguments()["path"].as_str().unwrap_or_default())
        else {
            return ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path is invalid".into(),
            };
        };
        let file_contents = call.arguments()["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let expected_hash = call.arguments()["expected_hash"]
            .as_str()
            .map(|value| ContentHash::new(value.to_owned()))
            .transpose();
        let Ok(expected_hash) = expected_hash else {
            return ToolOutcome::Error {
                code: "invalid_hash".into(),
                message: "expected content hash is invalid".into(),
            };
        };
        let bytes = file_contents.into_bytes();
        match self
            .write_project_file_for_turn(
                project,
                root,
                context,
                path,
                expected_hash,
                bytes,
                cancellation,
            )
            .await
        {
            Ok(Some(result)) => ToolOutcome::Success {
                content: vec![hull_core::ContentBlock::Text {
                    text: if result.undo_unavailable {
                        format!(
                            "installed {} {}; undo is unavailable for this tool round because a complete before-image was not retained",
                            result.path, result.new_hash
                        )
                    } else {
                        format!("installed {} {}", result.path, result.new_hash)
                    },
                }],
            },
            Ok(None) => ToolOutcome::Error {
                code: "write_conflict".into(),
                message: "project file changed before the write could be installed".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                ProviderError::Cancelled,
            ))) => ToolOutcome::Cancelled,
            Err(project_mutation::ProjectMutationWriteError::InvalidPath) => ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path or root is invalid".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::OutcomeUnknown) => {
                ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "project file may have changed; read it again before retrying".into(),
                }
            }
            Err(project_mutation::ProjectMutationWriteError::Io) => ToolOutcome::Error {
                code: "write_failed".into(),
                message: "project file could not be atomically replaced".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Runtime(_)) => ToolOutcome::Error {
                code: "write_failed".into(),
                message: "project file could not be written".into(),
            },
        }
    }
}

fn validate_file_arguments(name: &str, call: &ToolCall) -> Result<(), RuntimeError> {
    if name == "project.apply_patch" {
        return Ok(());
    }
    ProjectRelativePath::new(call.arguments()["path"].as_str().unwrap_or_default())
        .map_err(|_| RuntimeError::InvalidToolArguments)?;
    if name == "project.write_file" {
        let hash = &call.arguments()["expected_hash"];
        if !hash.is_null()
            && hash
                .as_str()
                .and_then(|value| ContentHash::new(value).ok())
                .is_none()
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
    }
    if name == "project.edit"
        && call.arguments()["old_string"]
            .as_str()
            .is_none_or(str::is_empty)
    {
        return Err(RuntimeError::InvalidToolArguments);
    }
    Ok(())
}

impl ToolRegistration {
    /// Registers a read-only file tool bound to one project root.
    #[must_use]
    pub fn project_file_read(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.read_file",
            serde_json::json!({
                "type": "object",
                "description": "Read UTF-8 project text. Path-only returns the full read for small files and the first bounded page for oversized files. Continue a page by passing its next_offset and version, with max_bytes<=65536. Offsets are bytes at UTF-8 boundaries; page ends round down to a boundary. Paged responses include exact coverage and a full observed-content hash, not an atomic snapshot. Any successful read records the whole-file hash for later edits by this seat, including reads of one page.",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer", "description": "Nonnegative byte offset at a UTF-8 boundary."},
                    "max_bytes": {"type": "integer", "description": "Page byte budget from 4 through 65536, inclusive."},
                    "version": {"type": "string", "minLength": 64, "maxLength": 64, "description": "64 hexadecimal characters from the previous page's version."}
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectFileRead {
            schema,
            project,
            root: root.into(),
        }))
    }
}

impl ToolRegistration {
    /// Registers an atomic project-file write tool bound to one project root.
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
        Self::new(Arc::new(ProjectFileWrite {
            schema,
            project,
            root: root.into(),
        }))
    }
}

impl ToolRegistration {
    /// Registers a read-before-edit project tool bound to one root.
    #[must_use]
    pub fn project_edit(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.edit",
            serde_json::json!({
                "type": "object",
                "description": "Edit a UTF-8 file previously read or written by this seat, including files above 1 MiB. Staging uses bounded memory and temporary disk space. A paged read records the whole-file hash. Reads remain valid across rounds and runs until the file changes or a mutation outcome is unknown. old_string must match uniquely, with exact matches tried before a line-ending and trailing-space normalized fallback. replace_all explicitly replaces every match. Replacement newlines use the file dominant line ending.",
                "properties": {
                    "path": {"type": "string"},
                    "old_string": {"type": "string"},
                    "new_string": {"type": "string"},
                    "replace_all": {"type": "boolean"}
                },
                "required": ["path", "old_string", "new_string"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectEdit {
            schema,
            project,
            root: root.into(),
        }))
    }
}

impl ToolRegistration {
    /// Registers a patch-application tool bound to one project root.
    #[must_use]
    pub fn project_apply_patch(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.apply_patch",
            serde_json::json!({
                "type": "object",
                "description": "Apply a V4A patch. Every existing target must have been read or successfully written by this seat and still match its recorded whole-file hash. Revoked authority requires a fresh read; unresolved pending project recovery blocks all tools. All targets are checked before any file is installed. New files do not require a prior read.",
                "properties": {"patch": {"type": "string"}},
                "required": ["patch"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectApplyPatch {
            schema,
            project,
            root: root.into(),
        }))
    }
}
