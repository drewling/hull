use super::RuntimeProjectData;

/// Creates a real project for tests whose subject is project work, not empty-host startup.
pub(crate) fn create_host_project(host: &super::RuntimeHost) -> RuntimeProjectData {
    use hull_core::{CommandId, ProjectId};

    let data = host.data();
    let data_dir = data
        .project_contexts
        .data_dir()
        .expect("test host data directory");
    let project_root = data_dir.join("test-project");
    std::fs::create_dir_all(&project_root).expect("test project directory");
    let project = ProjectId::new();
    super::tests::block_on_without_tokio(data.submit_project_command(move |runtime| async move {
        runtime
            .create_project(
                CommandId::new(),
                project,
                "Test project".into(),
                project_root,
            )
            .await
    }))
    .expect("explicit test project creation");
    std::fs::write(data_dir.join("project-id"), project.to_string()).expect("saved test selection");
    data.for_project(project, "Test project")
}

pub(crate) fn create_routed_question(
    data: &RuntimeProjectData,
    store: &hull_runtime::Store,
) -> hull_runtime::AnswerDecisionInput {
    super::decisions::tests::create_routed_question(data, store)
}
