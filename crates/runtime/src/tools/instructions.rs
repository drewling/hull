use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::project_mutation::ProjectMutationContext;
use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, ToolSchema};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) struct ProjectUpdateLeadSeatInstructions {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectUpdateLeadSeatInstructions {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::ProjectLead(self.project)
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
            Ok(crate::portable_instruction_update::update(
                runtime,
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

pub(super) struct ProjectSetWorkingDirectory {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
}

impl RuntimeTool for ProjectSetWorkingDirectory {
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
            let attempt = tool_execution_context.attempt;
            let Self { root, .. } = self;
            Ok(crate::seat_working_directory_tool::set_working_directory(
                runtime,
                root.clone(),
                context,
                attempt,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

impl ToolRegistration {
    /// Registers the project lead's updater for an existing portable seat-instruction source.
    #[must_use]
    pub fn project_update_lead_seat_instructions(
        project: ProjectId,
        root: impl Into<PathBuf>,
    ) -> Self {
        let schema = schema(
            "project.update_lead_seat_instructions",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "instructions": {"type": "string", "description": "Replacement text for the existing portable lead-seat instruction file."}
                },
                "required": ["instructions"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectUpdateLeadSeatInstructions {
            schema,
            project,
            root: root.into(),
        }))
    }
}

impl ToolRegistration {
    /// Registers the self-only project working-directory preference command.
    #[must_use]
    pub fn project_set_working_directory(project: ProjectId, root: impl Into<PathBuf>) -> Self {
        let schema = schema(
            "project.set_working_directory",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": ["string", "null"], "description": "Project-relative directory. Use null to return to the project root."},
                    "expected_revision": {"type": "integer", "description": "The CWD revision shown in the current Runtime environment context."}
                },
                "required": ["path", "expected_revision"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectSetWorkingDirectory {
            schema,
            project,
            root: root.into(),
        }))
    }
}
