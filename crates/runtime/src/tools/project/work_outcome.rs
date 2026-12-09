use super::{ToolRegistration, schema};
use hull_core::ProjectId;

impl ToolRegistration {
    /// Registers a bounded, run-owner read of a task's canonical work outcome.
    #[must_use]
    pub fn project_read_work_outcome(project: ProjectId) -> Self {
        let schema = project_read_work_outcome_schema();
        Self::new(std::sync::Arc::new(super::super::ReadWorkOutcomeTool {
            project,
            schema,
        }))
    }
}

pub(crate) fn project_read_work_outcome_schema() -> hull_core::ToolSchema {
    schema(
        "project.read_work_outcome",
        serde_json::json!({
            "type": "object",
            "description": "Read a bounded page of a task's canonical completion or cancellation outcome. Pass next_cursor unchanged to continue; each request rechecks the current run owner and project scope.",
            "properties": {
                "task_id": {"type": "string", "description": "Task UUID whose recorded outcome should be read."},
                "cursor": {
                    "type": ["object", "null"],
                    "properties": {
                        "project": {"type": "string"},
                        "task": {"type": "string"},
                        "kind": {"type": "string", "enum": ["completion", "cancellation"]},
                        "outcome_revision": {"type": "integer"},
                        "text_offset": {"type": "integer"},
                        "evidence_offset": {"type": "integer"}
                    },
                    "required": ["project", "task", "kind", "outcome_revision", "text_offset", "evidence_offset"],
                    "additionalProperties": false,
                    "description": "Pass the previous page's next_cursor unchanged. It binds the task, outcome kind and revision, text byte offset, and evidence offset."
                }
            },
            "required": ["task_id"],
            "additionalProperties": false
        }),
    )
}
