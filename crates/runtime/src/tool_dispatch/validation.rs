use super::{
    ContentHash, Path, ProjectRelativePath, RunContext, RuntimeError, ToolBackend, ToolCall,
    validate_project_shell_arguments,
};

#[allow(
    clippy::too_many_lines,
    reason = "Backend-specific argument validation is kept in one exhaustive guard before tool dispatch."
)]
pub(super) fn validate_tool_backend(
    backend: &ToolBackend,
    context: &RunContext,
    call: &ToolCall,
) -> Result<(), RuntimeError> {
    let scan_project = match backend {
        ToolBackend::ProjectGrep { project, .. }
        | ToolBackend::ProjectGlob { project, .. }
        | ToolBackend::ProjectListDir { project, .. } => Some(*project),
        _ => None,
    };
    if let Some(project) = scan_project {
        let arguments = call.arguments();
        let path_is_valid = arguments.get("path").is_none_or(|path| {
            path.as_str().is_some_and(|path| {
                path.is_empty() || path == "." || ProjectRelativePath::new(path.to_owned()).is_ok()
            })
        });
        let safe_pattern = |field: &str| {
            arguments
                .get(field)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|pattern| {
                    !pattern.is_empty()
                        && !Path::new(pattern).is_absolute()
                        && !pattern.split('/').any(|component| component == "..")
                        && pattern.len() <= 1024
                })
        };
        let integer_in = |field: &str, minimum: u64, maximum: u64| {
            arguments.get(field).is_none_or(|value| {
                value
                    .as_u64()
                    .is_some_and(|number| (minimum..=maximum).contains(&number))
            })
        };
        let valid = match backend {
            ToolBackend::ProjectGrep { .. } => {
                safe_pattern("pattern")
                    && arguments.get("glob").is_none_or(|_| safe_pattern("glob"))
                    && integer_in("context", 0, 10)
                    && integer_in("head_limit", 1, 250)
            }
            ToolBackend::ProjectGlob { .. } => {
                safe_pattern("pattern") && integer_in("head_limit", 1, 250)
            }
            ToolBackend::ProjectListDir { .. } => {
                integer_in("depth", 1, 5) && integer_in("max_entries", 1, 500)
            }
            _ => false,
        };
        return if context.scope.project() == project && path_is_valid && valid {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    if let ToolBackend::BoundedProcess {
        project,
        max_input_bytes,
        ..
    } = backend
    {
        let input = call.arguments()["input"].as_str();
        return if context.scope.project() == *project
            && input.is_some_and(|value| value.len() <= *max_input_bytes)
        {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    if let ToolBackend::ProjectCreatePod { project }
    | ToolBackend::ProjectCreateSeat { project }
    | ToolBackend::ProjectRenamePod { project }
    | ToolBackend::ProjectRenameSeat { project }
    | ToolBackend::ProjectSetSeatPod { project }
    | ToolBackend::ProjectUpdateLeadSeatInstructions { project, .. }
    | ToolBackend::ProjectSetWorkingDirectory { project, .. }
    | ToolBackend::ProjectDelegateWork { project }
    | ToolBackend::ProjectHandoffWork { project }
    | ToolBackend::ProjectCompleteWork { project }
    | ToolBackend::ProjectCancelWork { project }
    | ToolBackend::ProjectListSeats { project }
    | ToolBackend::ProjectListActiveWork { project }
    | ToolBackend::ProjectReadTaskResult { project }
    | ToolBackend::ProjectListMissions { project }
    | ToolBackend::ProjectCreateMission { project }
    | ToolBackend::ProjectCreateSlice { project }
    | ToolBackend::ProjectReadSeatPlan { project }
    | ToolBackend::ProjectCreateRoutine { project }
    | ToolBackend::ProjectCreateOwnRoutine { project }
    | ToolBackend::ProjectListOwnRoutines { project }
    | ToolBackend::ProjectCancelOwnRoutine { project } = backend
    {
        return if context.scope.project() == *project {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    if matches!(backend, ToolBackend::ProjectShell) {
        return validate_project_shell_arguments(call.arguments());
    }
    if let ToolBackend::ProjectApplyPatch { project, root } = backend {
        return if context.scope.project() == *project
            && root.is_dir()
            && call
                .arguments()
                .get("patch")
                .and_then(serde_json::Value::as_str)
                .is_some()
        {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    let (project, is_write) = match backend {
        ToolBackend::Host(_) | ToolBackend::Skill { .. } => return Ok(()),
        ToolBackend::ProjectShell => return Err(RuntimeError::InvalidToolArguments),
        ToolBackend::Mcp { project, .. } => {
            return if context.scope.project() == *project {
                Ok(())
            } else {
                Err(RuntimeError::InvalidToolArguments)
            };
        }
        ToolBackend::ProjectFileRead { project, .. } => (*project, false),
        ToolBackend::ProjectFileWrite { project, .. }
        | ToolBackend::ProjectEdit { project, .. } => (*project, true),
        ToolBackend::ProjectGrep { .. }
        | ToolBackend::ProjectGlob { .. }
        | ToolBackend::ProjectListDir { .. }
        | ToolBackend::ProjectApplyPatch { .. }
        | ToolBackend::ProjectCreatePod { .. }
        | ToolBackend::ProjectCreateSeat { .. }
        | ToolBackend::ProjectRenamePod { .. }
        | ToolBackend::ProjectRenameSeat { .. }
        | ToolBackend::ProjectSetSeatPod { .. }
        | ToolBackend::ProjectUpdateLeadSeatInstructions { .. }
        | ToolBackend::ProjectSetWorkingDirectory { .. }
        | ToolBackend::ProjectDelegateWork { .. }
        | ToolBackend::ProjectHandoffWork { .. }
        | ToolBackend::ProjectCompleteWork { .. }
        | ToolBackend::ProjectCancelWork { .. }
        | ToolBackend::ProjectListSeats { .. }
        | ToolBackend::ProjectListActiveWork { .. }
        | ToolBackend::ProjectReadTaskResult { .. }
        | ToolBackend::ProjectListMissions { .. }
        | ToolBackend::ProjectCreateMission { .. }
        | ToolBackend::ProjectCreateSlice { .. }
        | ToolBackend::ProjectReadSeatPlan { .. }
        | ToolBackend::ProjectCreateRoutine { .. }
        | ToolBackend::ProjectCreateOwnRoutine { .. }
        | ToolBackend::ProjectListOwnRoutines { .. }
        | ToolBackend::ProjectCancelOwnRoutine { .. }
        | ToolBackend::BoundedProcess { .. } => {
            return Err(RuntimeError::InvalidToolBackendDispatch);
        }
    };
    if context.scope.project() != project
        || ProjectRelativePath::new(
            call.arguments()["path"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
        .is_err()
    {
        return Err(RuntimeError::InvalidToolArguments);
    }
    if is_write && !matches!(backend, ToolBackend::ProjectEdit { .. }) {
        if call.arguments()["content"].as_str().is_none() {
            return Err(RuntimeError::InvalidToolArguments);
        }
        let expected_hash = &call.arguments()["expected_hash"];
        if !expected_hash.is_null()
            && expected_hash
                .as_str()
                .and_then(|value| ContentHash::new(value.to_owned()).ok())
                .is_none()
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
    }
    if matches!(backend, ToolBackend::ProjectEdit { .. })
        && (call.arguments()["old_string"]
            .as_str()
            .is_none_or(str::is_empty)
            || call.arguments()["new_string"].as_str().is_none()
            || call
                .arguments()
                .get("replace_all")
                .is_some_and(|value| !value.is_boolean()))
    {
        return Err(RuntimeError::InvalidToolArguments);
    }
    Ok(())
}

#[cfg(test)]
mod validation_tests {
    use super::*;
    use hull_core::{ProjectId, RunId, Scope, SeatId, TaskId, ToolCallId};
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn project_edit_accepts_old_and_new_strings_above_one_mebibyte() {
        let project = ProjectId::new();
        let context = RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(project, None, None).expect("valid project scope"),
            SeatId::new(),
            Vec::new(),
        );
        let large_text = "x".repeat(1024 * 1024 + 1);
        let call = ToolCall::new(
            ToolCallId::new(),
            "project.edit",
            json!({
                "path": "large.txt",
                "old_string": large_text.clone(),
                "new_string": large_text
            }),
        )
        .expect("valid edit tool call");
        let backend = ToolBackend::ProjectEdit {
            project,
            root: PathBuf::from("project"),
        };

        assert!(validate_tool_backend(&backend, &context, &call).is_ok());
    }

    #[test]
    fn own_routine_backend_is_scoped_to_its_project() {
        let project = ProjectId::new();
        let context = RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(project, None, None).expect("valid project scope"),
            SeatId::new(),
            Vec::new(),
        );
        let call = ToolCall::new(ToolCallId::new(), "project.create_own_routine", json!({}))
            .expect("valid own-routine tool call");
        let backend = ToolBackend::ProjectCreateOwnRoutine { project };

        assert!(validate_tool_backend(&backend, &context, &call).is_ok());

        let foreign_context = RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(ProjectId::new(), None, None).expect("valid foreign project scope"),
            SeatId::new(),
            Vec::new(),
        );
        assert!(matches!(
            validate_tool_backend(&backend, &foreign_context, &call),
            Err(RuntimeError::InvalidToolArguments)
        ));
    }

    #[test]
    fn read_task_result_backend_is_scoped_to_its_project() {
        let project = ProjectId::new();
        let context = RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(project, None, None).expect("valid project scope"),
            SeatId::new(),
            Vec::new(),
        );
        let call = ToolCall::new(
            ToolCallId::new(),
            "project.read_task_result",
            json!({"task_id": TaskId::new().to_string()}),
        )
        .expect("valid task-result tool call");
        let backend = ToolBackend::ProjectReadTaskResult { project };

        assert!(validate_tool_backend(&backend, &context, &call).is_ok());

        let foreign_context = RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(ProjectId::new(), None, None).expect("valid foreign project scope"),
            SeatId::new(),
            Vec::new(),
        );
        assert!(matches!(
            validate_tool_backend(&backend, &foreign_context, &call),
            Err(RuntimeError::InvalidToolArguments)
        ));
    }
}
