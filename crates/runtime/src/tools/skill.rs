use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::skill_tool;
use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, ToolSchema};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) struct Skill {
    pub(super) schema: ToolSchema,
    pub(super) project_root: Option<(ProjectId, PathBuf)>,
    pub(super) user_root: Option<PathBuf>,
}

impl RuntimeTool for Skill {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        self.project_root
            .as_ref()
            .map_or(ToolScope::Host, |(project, _)| ToolScope::Project(*project))
    }
    fn skill_roots(&self) -> Option<(Option<&Path>, Option<&Path>)> {
        Some((
            self.project_root.as_ref().map(|(_, root)| root.as_path()),
            self.user_root.as_deref(),
        ))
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
            let Self {
                project_root,
                user_root,
                ..
            } = self;
            Ok({
                let project = super::project_of(context)?;
                let roster = runtime.project_roster(project, 1).await?;
                let project_root = project_root
                    .as_ref()
                    .filter(|(registered_project, _)| *registered_project == project)
                    .map_or(roster.project.root, |(_, root)| root.clone());
                let user_root = user_root.clone();
                let arguments = call
                    .arguments()
                    .as_object()
                    .ok_or(RuntimeError::InvalidToolArguments)?;
                let name = arguments
                    .get("name")
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::to_owned)
                            .ok_or(RuntimeError::InvalidToolArguments)
                    })
                    .transpose()?;
                skill_tool::dispatch(
                    cancellation,
                    runtime.blocking_call(move || {
                        Ok(skill_tool::invoke(
                            Some(&project_root),
                            user_root.as_deref(),
                            name.as_deref(),
                        ))
                    }),
                )
                .await
            })
        })
    }
}

impl ToolRegistration {
    /// Registers an explicit, read-only skill loader for the current project and user roots.
    #[must_use]
    pub fn skill(user_root: impl Into<PathBuf>) -> Self {
        Self::skill_with_roots(None, Some(user_root.into()))
    }
}

impl ToolRegistration {
    pub(crate) fn skill_for_project(
        project: ProjectId,
        project_root: &Path,
        user_root: Option<PathBuf>,
    ) -> Self {
        Self::skill_with_roots(Some((project, project_root.to_path_buf())), user_root)
    }
}

impl ToolRegistration {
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
        Self::new(Arc::new(Skill {
            schema,
            project_root,
            user_root,
        }))
    }
}
