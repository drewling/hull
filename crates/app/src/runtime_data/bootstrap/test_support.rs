use super::RuntimeProjectData;
use hull_runtime::{AnswerDecisionInput, Runtime, Store};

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
    store: &Store,
) -> AnswerDecisionInput {
    super::decisions::tests::create_routed_question(data, store)
}

pub(crate) fn decision_runtime_fixture() -> (
    tempfile::TempDir,
    Store,
    Runtime,
    tokio::runtime::Runtime,
    RuntimeProjectData,
) {
    use hull_core::{CommandId, ProjectId};

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Test project".into(),
            root.path().to_path_buf(),
        ))
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    (root, store, runtime, executor, data)
}
