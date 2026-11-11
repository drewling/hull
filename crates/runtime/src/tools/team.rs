use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::Runtime;
use crate::team_composition;
use hull_core::{ProjectId, ToolSchema};
use std::sync::Arc;

pub(super) struct ProjectCreatePod {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCreatePod {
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
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, .. } = self;
            Ok(team_composition::create_pod(
                runtime,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectCreateSeat {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCreateSeat {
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
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, .. } = self;
            Ok(team_composition::create_seat(
                runtime,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectRenamePod {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectRenamePod {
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
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, .. } = self;
            Ok(team_composition::rename_pod(
                runtime,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectRenameSeat {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectRenameSeat {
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
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, .. } = self;
            Ok(team_composition::rename_seat(
                runtime,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectSetSeatPod {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectSetSeatPod {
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
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, .. } = self;
            Ok(team_composition::set_seat_pod(
                runtime,
                *project,
                context.owner,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectListSeats {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectListSeats {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::ProjectLead(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                call, cancellation, ..
            } = invocation;
            let Self { project, .. } = self;
            Ok(team_composition::list_project_seats(runtime, *project, &call, cancellation).await)
        })
    }
}

pub(super) struct ProjectListActiveWork {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectListActiveWork {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::ProjectLead(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation { cancellation, .. } = invocation;
            let Self { project, .. } = self;
            Ok(team_composition::list_project_active_work(runtime, *project, cancellation).await)
        })
    }
}

pub(super) struct ProjectReadTaskResult {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectReadTaskResult {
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
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let Self { project, .. } = self;
            Ok(team_composition::read_project_task_result(
                runtime,
                *project,
                context.owner,
                context.run,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

impl ToolRegistration {
    /// Registers the project-scoped team command for creating a pod.
    #[must_use]
    pub fn project_create_pod(project: ProjectId) -> Self {
        let schema = schema(
            "project.create_pod",
            serde_json::json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectCreatePod { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers the project lead's command for creating a seat and sending its first instructions.
    #[must_use]
    pub fn project_create_seat(project: ProjectId) -> Self {
        let schema = schema(
            "project.create_seat",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "instructions": {"type": "string", "description": "Instructions sent as the new seat's first delegated message. They are not stored as a reusable prompt. Provide this or instructions_path, but not both."},
                    "instructions_path": {"type": "string", "description": "Project-relative file whose contents are sent as the new seat's first delegated message. Provide this or instructions, but not both."},
                    "pod": {"type": ["string", "null"], "description": "Optional project pod for the new seat."}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectCreateSeat { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers the project-scoped team command for assigning, moving, or unassigning a seat.
    #[must_use]
    pub fn project_set_seat_pod(project: ProjectId) -> Self {
        let schema = schema(
            "project.set_seat_pod",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "seat": {"type": "string"},
                    "pod": {"type": ["string", "null"]}
                },
                "required": ["seat", "pod"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectSetSeatPod { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers the project-scoped team command for renaming a pod.
    #[must_use]
    pub fn project_rename_pod(project: ProjectId) -> Self {
        let schema = schema(
            "project.rename_pod",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "pod": {"type": "string"},
                    "name": {"type": "string"}
                },
                "required": ["pod", "name"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectRenamePod { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers the project-scoped team command for renaming a seat.
    #[must_use]
    pub fn project_rename_seat(project: ProjectId) -> Self {
        let schema = schema(
            "project.rename_seat",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "seat": {"type": "string"},
                    "name": {"type": "string"}
                },
                "required": ["seat", "name"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectRenameSeat { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers a read-only, project-scoped seat roster for the designated project lead.
    #[must_use]
    pub fn project_list_seats(project: ProjectId) -> Self {
        let schema = schema(
            "project.list_seats",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "cursor": {
                        "type": ["object", "null"],
                        "properties": {
                            "project": {"type": "string"},
                            "high_water": {"type": "integer"},
                            "created_at": {"type": "string"},
                            "seat": {"type": "string"}
                        },
                        "required": ["project", "high_water", "created_at", "seat"],
                        "additionalProperties": false,
                        "description": "Pass the previous page's next_cursor unchanged. It continues the roster as it existed at the first page's project event high-water; seats created later are excluded. Omit or pass null for the first page."
                    }
                },
                "required": [],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectListSeats { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers the current project's active-work projection for its designated lead.
    #[must_use]
    pub fn project_list_active_work(project: ProjectId) -> Self {
        Self::new(Arc::new(ProjectListActiveWork {
            project,
            schema: schema(
                "project.list_active_work",
                serde_json::json!({
                    "type": "object",
                    "properties": {},
                    "required": [],
                    "additionalProperties": false
                }),
            ),
        }))
    }
}

impl ToolRegistration {
    /// Registers a read-only lookup of a task's latest run result for the designated Lead.
    #[must_use]
    pub fn project_read_task_result(project: ProjectId) -> Self {
        let schema = schema(
            "project.read_task_result",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "task_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "ID of a task in the current project. Returns its latest run state and final assistant text when that run completed."
                    }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectReadTaskResult { schema, project }))
    }
}
