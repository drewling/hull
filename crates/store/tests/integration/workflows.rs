use crate::{create_project, create_work, new_run, team, work};
use hull_core::{RunTarget, Scope, TaskId};
use hull_store::StoreError;

#[test]
fn foreign_scope_and_owner_rejections_leave_no_work() {
    let (directory, store, project, owner) = team();
    let other_project = create_project(&store, directory.path());
    let before = store.project_work_page(project, None, 10).unwrap();
    let task = TaskId::new();
    let result = store.create_work(hull_core::CreateWorkInput {
        scope: Scope::of_project(other_project),
        ..work(project, task, owner)
    });
    assert!(result.is_err());
    assert_eq!(store.project_work_page(project, None, 10).unwrap(), before);
    assert!(store.work_snapshot(project, task, 10).is_err());
}

#[test]
fn blocker_gates_run_admission() {
    let (_directory, store, project, owner) = team();
    let task = create_work(&store, project, owner);
    let block = |reason: Option<&str>| {
        store
            .set_task_blocked(task, owner, reason.map(str::to_owned))
            .unwrap();
        store.work_snapshot(project, task, 10).unwrap()
    };
    let blocked = block(Some("Awaiting input"));
    assert_eq!(blocked.blocked_reason.as_deref(), Some("Awaiting input"));

    let new_run = new_run(RunTarget::Project { project, task }, owner);
    assert!(matches!(
        store.begin_run(&new_run),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.admit_generate(&new_run, hull_store::GenerateAdmissionOptions::default()),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert!(matches!(
        store.transcript_page(Some(project), new_run.id, None, 1, 1024),
        Err(StoreError::Run(hull_store::RunErrorKind::NotFound))
    ));

    assert_eq!(block(None).blocked_reason, None);
    store.begin_run(&new_run).unwrap();
    block(Some("Pause before provider attempt"));
    block(None);
}
