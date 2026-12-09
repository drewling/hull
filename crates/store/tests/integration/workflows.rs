use hull_core::CreateWorkInput;
use hull_core::{ProjectId, RunId, Scope, SeatId, TaskId};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn database(directory: &TempDir) -> std::path::PathBuf {
    directory.path().join("hull.sqlite3")
}

fn create_project_and_owner(store: &Store) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(
            project,
            "Workflow project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(project, owner, "Owner", "worker")
        .unwrap();
    (project, owner)
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> TaskId {
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Implement a feature".to_owned(),
            outcome: "Feature is usable".to_owned(),
            done_condition: "Public behavior is verified".to_owned(),
            owner,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .unwrap();
    task
}

#[test]
fn foreign_scope_and_owner_rejections_leave_no_work() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let other_project = ProjectId::new();
    store
        .create_project(other_project, "Other", std::path::Path::new("/project"))
        .unwrap();
    let before = store.project_work_page(project, None, 10).unwrap();
    let task = TaskId::new();
    let result = store.create_work(CreateWorkInput {
        task,
        scope: Scope::new(other_project, None, None).unwrap(),
        title: "Foreign".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done".to_owned(),
        owner,
        input: vec![hull_core::Message::new(
            hull_core::MessageId::new(),
            hull_core::Role::User,
            vec![hull_core::ContentBlock::Text {
                text: "Do the requested work.".into(),
            }],
        )],
    });
    assert!(result.is_err());
    assert_eq!(store.project_work_page(project, None, 10).unwrap(), before);
    assert!(store.work_snapshot(project, task, 10).is_err());
}

#[test]
fn blocker_gates_run_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let task = create_work(&store, project, owner);
    store
        .set_task_blocked(task, owner, Some("Awaiting input".to_owned()))
        .unwrap();
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.blocked_reason.as_deref(), Some("Awaiting input"));

    let run = RunId::new();
    let new_run = hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    assert!(matches!(
        store.begin_run(&new_run),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));

    let blocked_before_admission = store.work_snapshot(project, task, 10).unwrap();
    let generated = store.admit_generate(&new_run, hull_store::GenerateAdmissionOptions::default());
    assert!(matches!(
        generated,
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    assert_eq!(
        store.work_snapshot(project, task, 10).unwrap(),
        blocked_before_admission
    );
    assert!(matches!(
        store.transcript_page(Some(project), run, None, 1, 1024),
        Err(StoreError::Run(hull_store::RunErrorKind::NotFound))
    ));

    store.set_task_blocked(task, owner, None).unwrap();
    let unblocked = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(unblocked.blocked_reason, None);

    store.begin_run(&new_run).unwrap();
    store
        .set_task_blocked(
            task,
            owner,
            Some("Pause before provider attempt".to_owned()),
        )
        .unwrap();
    assert!(matches!(
        store.switch_route(
            run,
            "route",
            "model",
            &hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![]
            )
        ),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    store.set_task_blocked(task, owner, None).unwrap();
}
