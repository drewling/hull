use super::{RuntimeError, ToolBackend, ToolCall};
use hull_core::RunContext;

pub(super) fn validate_tool_backend(
    backend: &ToolBackend,
    context: &RunContext,
    call: &ToolCall,
) -> Result<(), RuntimeError> {
    match backend {
        ToolBackend::Host(tool) | ToolBackend::BuiltinWeb(tool)
            if !tool.validate(context, call) =>
        {
            Err(RuntimeError::InvalidToolArguments)
        }
        // Dispatch checks project ownership; MCP validates the call against its session catalog;
        // lead tools validate their own arguments; a tool that needs a project never runs.
        ToolBackend::Mcp { .. }
        | ToolBackend::Host(_)
        | ToolBackend::BuiltinWeb(_)
        | ToolBackend::Lead
        | ToolBackend::ProjectRequired => Ok(()),
    }
}

#[cfg(test)]
mod validation_tests {
    use super::*;
    use hull_core::{ProjectId, RunId, SeatId, TaskId, ToolCallId};
    use serde_json::json;

    #[test]
    fn project_tool_backends_accept_only_their_registered_project() {
        use crate::tools::ToolRegistration;

        let project = ProjectId::new();
        let context = |project| RunContext {
            run: RunId::new(),
            owner: SeatId::new(),
            target: hull_core::RunTarget::Project {
                project,
                task: TaskId::new(),
            },
        };
        let own = context(project);
        let foreign = context(ProjectId::new());
        let task = json!({"task_id": TaskId::new().to_string()});
        for (registration, name, arguments) in [
            (
                ToolRegistration::project_create_own_routine(project),
                "project.create_own_routine",
                json!({}),
            ),
            (
                ToolRegistration::project_read_routine_status(project),
                "project.read_routine_status",
                json!({"routine_id":hull_core::RoutineId::new()}),
            ),
            (
                ToolRegistration::project_read_work_outcome(project),
                "project.read_work_outcome",
                task.clone(),
            ),
            (
                ToolRegistration::project_read_task_result(project),
                "project.read_task_result",
                task,
            ),
        ] {
            let call = ToolCall::new(ToolCallId::new(), name, arguments).unwrap();
            assert!(
                validate_tool_backend(&registration.backend, &own, &call).is_ok(),
                "{name}"
            );
            assert!(
                matches!(
                    validate_tool_backend(&registration.backend, &foreign, &call),
                    Err(RuntimeError::InvalidToolArguments)
                ),
                "{name}"
            );
        }
    }
}
