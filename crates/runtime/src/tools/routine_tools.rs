use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::Runtime;
use hull_core::{ProjectId, ToolSchema};
use std::sync::Arc;

pub(super) struct ProjectCreateRoutine {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCreateRoutine {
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
            Ok(crate::tools::routine::create_routine(
                runtime,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectCreateOwnRoutine {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCreateOwnRoutine {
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
            Ok(crate::tools::routine::create_own_routine(
                runtime,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectListOwnRoutines {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectListOwnRoutines {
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
            Ok(crate::tools::routine::list_own_routines(
                runtime,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectCancelOwnRoutine {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCancelOwnRoutine {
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
            Ok(crate::tools::routine::cancel_own_routine(
                runtime,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

impl ToolRegistration {
    /// Registers routine creation, available only to the designated project lead.
    #[must_use]
    pub fn project_create_routine(project: ProjectId) -> Self {
        let schema = schema(
            "project.create_routine",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "instruction": {"type": "string"},
                    "target": {"type": "string"},
                    "schedule_kind": {
                        "type": "string",
                        "enum": ["one_off", "daily", "weekly"],
                        "description": "Use one_off for a single RFC 3339 datetime, daily for a local time every day, or weekly for a local time on selected weekdays."
                    },
                    "at": {
                        "type": "string",
                        "description": "Required for one_off: an RFC 3339 datetime with an explicit UTC offset, for example 2026-10-29T09:00:00-05:00."
                    },
                    "time": {
                        "type": "string",
                        "description": "Required for daily and weekly: local 24-hour time in HH:MM form, for example 09:30."
                    },
                    "timezone": {
                        "type": "string",
                        "description": "Required for daily and weekly: an IANA time zone such as America/Chicago."
                    },
                    "weekdays": {
                        "type": "array",
                        "items": {"type": "integer"},
                        "description": "Required for weekly: distinct weekday numbers, Monday=1 through Sunday=7."
                    }
                },
                "required": ["title", "instruction", "target", "schedule_kind"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectCreateRoutine { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers creation of a one-off routine targeted only to the calling seat.
    #[must_use]
    pub fn project_create_own_routine(project: ProjectId) -> Self {
        let schema = schema(
            "project.create_own_routine",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "instruction": {"type": "string"},
                    "at": {
                        "type": "string",
                        "description": "Required RFC 3339 datetime with an explicit UTC offset, for example 2026-11-02T09:00:00-06:00. The routine will target your seat only."
                    }
                },
                "required": ["title", "instruction", "at"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectCreateOwnRoutine { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers a bounded read-only listing of routines targeted to the calling seat.
    #[must_use]
    pub fn project_list_own_routines(project: ProjectId) -> Self {
        let schema = schema(
            "project.list_own_routines",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "offset": {
                        "type": "integer",
                        "description": "Optional project-list offset from the previous page response."
                    }
                },
                "required": [],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectListOwnRoutines { schema, project }))
    }
}

impl ToolRegistration {
    /// Registers cancellation of a routine targeted to the calling seat.
    #[must_use]
    pub fn project_cancel_own_routine(project: ProjectId) -> Self {
        let schema = schema(
            "project.cancel_own_routine",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "routine_id": {
                        "type": "string",
                        "description": "ID of a routine targeted to your seat."
                    }
                },
                "required": ["routine_id"],
                "additionalProperties": false
            }),
        );
        Self::new(Arc::new(ProjectCancelOwnRoutine { schema, project }))
    }
}
