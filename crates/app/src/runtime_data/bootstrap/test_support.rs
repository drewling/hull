use super::RuntimeProjectData;

pub(crate) fn runtime_project_data(
    runtime: hull_runtime::Runtime,
    executor: tokio::runtime::Handle,
    project: hull_core::ProjectId,
    project_name: impl Into<String>,
) -> RuntimeProjectData {
    runtime_project_data_with_data_dir(runtime, executor, project, project_name, None)
}

pub(crate) fn runtime_project_data_with_data_dir(
    runtime: hull_runtime::Runtime,
    executor: tokio::runtime::Handle,
    project: hull_core::ProjectId,
    project_name: impl Into<String>,
    data_dir: Option<std::path::PathBuf>,
) -> RuntimeProjectData {
    let route_settings = hull_runtime::HostProviderRouteSettings::default();
    let project_contexts = match data_dir {
        Some(data_dir) => super::ProjectRuntimeContexts::new(
            data_dir,
            Some(project),
            runtime.clone(),
            route_settings.clone(),
        ),
        None => super::project_contexts::test_support::without_data_dir(
            Some(project),
            runtime.clone(),
            route_settings.clone(),
        ),
    };
    let host = super::RuntimeHostData {
        project_contexts: std::sync::Arc::new(project_contexts),
        runtime,
        executor,
        tracker: std::sync::Arc::new(super::ReadTracker::new()),
        route_settings,
    };
    RuntimeProjectData {
        host,
        project,
        project_name: project_name.into(),
    }
}

pub(crate) fn runtime_host_data(
    runtime: hull_runtime::Runtime,
    executor: tokio::runtime::Handle,
    project: hull_core::ProjectId,
    route_settings: hull_runtime::HostProviderRouteSettings,
) -> super::RuntimeHostData {
    super::RuntimeHostData {
        project_contexts: std::sync::Arc::new(
            super::project_contexts::test_support::without_data_dir(
                Some(project),
                runtime.clone(),
                route_settings.clone(),
            ),
        ),
        runtime,
        executor,
        tracker: std::sync::Arc::new(super::ReadTracker::new()),
        route_settings,
    }
}

/// Creates a real project for tests whose subject is project work, not empty-host startup.
pub(crate) fn create_host_project(host: &super::RuntimeHost) -> RuntimeProjectData {
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::RuntimeCommand;

    let data = host.data();
    let data_dir = data
        .project_contexts
        .data_dir()
        .expect("test host data directory");
    let project_root = data_dir.join("test-project");
    std::fs::create_dir_all(&project_root).expect("test project directory");
    let project = ProjectId::new();
    super::tests::block_on_without_tokio(data.submit_project_command(
        RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Test project".into(),
            root: project_root,
        },
    ))
    .expect("explicit test project creation");
    std::fs::write(data_dir.join("project-id"), project.to_string()).expect("saved test selection");
    data.for_project(project, "Test project")
}

pub(crate) fn create_routed_question(
    data: &RuntimeProjectData,
) -> hull_runtime::AnswerDecisionInput {
    super::decisions::tests::create_routed_question(data)
}
