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
            "description": "Read one task's latest attempt and its saved completion or cancellation outcome. Attempt result and outcome paging are independent: pass each returned cursor unchanged to continue it. Each request rechecks the current run owner and project scope.",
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
                },
                "result_cursor": {
                    "type": ["string", "null"],
                    "description": "Pass attempt.next_cursor unchanged to continue a long latest-attempt result. A cursor from an earlier attempt returns the first page of the latest one."
                }
            },
            "required": ["task_id"],
            "additionalProperties": false
        }),
    )
}

pub(crate) fn host_work_outcome_schema() -> hull_core::ToolSchema {
    let base = project_read_work_outcome_schema();
    let mut value = base.schema;
    value["properties"]["project_id"] = serde_json::json!({
        "type": "string",
        "description": "ID of the project containing the task, from list_projects."
    });
    if let Some(required) = value["required"].as_array_mut() {
        required.push("project_id".into());
    }
    schema(&base.name, value)
}
