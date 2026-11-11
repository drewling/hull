use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::Runtime;
use crate::team_composition;
use hull_core::{ProjectId, ToolSchema};
use std::sync::Arc;

pub(super) struct ProjectListMissions {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectListMissions {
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
            Ok(team_composition::list_project_missions(runtime, *project, cancellation).await)
        })
    }
}

pub(super) struct ProjectCreateMission {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCreateMission {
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
            Ok(team_composition::create_mission(
                runtime,
                *project,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectCreateSlice {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCreateSlice {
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
            Ok(team_composition::create_slice(
                runtime,
                *project,
                context.run,
                context.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectReadSeatPlan {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectReadSeatPlan {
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
            Ok(team_composition::read_project_seat_plan(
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
    /// Registers the current project's mission and slice tree for its lead.
    #[must_use]
    pub fn project_list_missions(project: ProjectId) -> Self {
        Self::new(Arc::new(ProjectListMissions {
            project,
            schema: schema(
                "project.list_missions",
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
    /// Registers the project-scoped mission creation command for its trusted lead.
    #[must_use]
    pub fn project_create_mission(project: ProjectId) -> Self {
        let schema = schema(
            "project.create_mission",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "minLength": 1},
                    "goal": {"type": "string", "minLength": 1},
                    "done_condition": {"type": "string", "minLength": 1}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectCreateMission { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers the project-scoped slice creation command for its trusted lead.
    #[must_use]
    pub fn project_create_slice(project: ProjectId) -> Self {
        Self::new(Arc::new(ProjectCreateSlice {
            project,
            schema: schema(
                "project.create_slice",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "mission_id": {"type": "string", "description": "ID of an existing mission in the current project."},
                        "name": {"type": "string", "minLength": 1}
                    },
                    "required": ["mission_id", "name"],
                    "additionalProperties": false
                }),
            ),
        }))
    }
}

impl ToolRegistration {
    /// Registers a read-only saved-plan lookup for the designated project lead.
    #[must_use]
    pub fn project_read_seat_plan(project: ProjectId) -> Self {
        let schema = schema(
            "project.read_seat_plan",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "seat_id": {"type": "string", "description": "ID of a seat in the current project."}
                },
                "required": ["seat_id"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectReadSeatPlan { schema, project }))
    }
}
