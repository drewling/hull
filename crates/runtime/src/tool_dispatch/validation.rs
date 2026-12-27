use super::{RuntimeError, ToolBackend, ToolCall};
use hull_core::RunContext;

/// A project tool runs only for its own project: the run's, or the one the call targets.
/// Dispatch has already checked the arguments against the tool's schema.
pub(super) fn validate_tool_backend(
    backend: &ToolBackend,
    context: &RunContext,
    call: &ToolCall,
) -> Result<(), RuntimeError> {
    // Other backends check themselves: MCP against its session catalog, lead tools in
    // `tools::host`, and a tool that needs a project never runs.
    let (ToolBackend::Host(tool) | ToolBackend::BuiltinWeb(tool)) = backend else {
        return Ok(());
    };
    let Some(project) = tool.project_scope() else {
        return Ok(());
    };
    let target = call
        .arguments()
        .get("project_id")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    if context.project() == Some(project) || target == Some(project) {
        Ok(())
    } else {
        Err(RuntimeError::InvalidToolArguments)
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
                ToolRegistration::project_read_routine_status(project),
                "project.read_routine_status",
                json!({"routine_id":hull_core::RoutineId::new()}),
            ),
            (
                ToolRegistration::project_read_work_outcome(project),
                "project.read_work_outcome",
                task.clone(),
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
