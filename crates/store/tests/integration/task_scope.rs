use super::*;
use hull_core::{RunTarget, TaskId};

#[test]
fn admission_preserves_a_preexisting_task_when_its_seat_is_unavailable() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    drop(store);
    let (task, unavailable) = (TaskId::new(), SeatId::new());
    sql(&directory)
        .execute(
            "INSERT INTO tasks(id,project_id,title,owner) VALUES(?1,?2,?3,?4)",
            rusqlite::params![
                task.to_string(),
                project.to_string(),
                "Saved task",
                unavailable.to_string()
            ],
        )
        .unwrap();
    let store = open_store(&directory);
    let before = store.project_work_page(project, None, 10).unwrap();
    let result = store.begin_run(&new_run(RunTarget::Project { project, task }, unavailable));
    assert!(matches!(
        result,
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert_eq!(store.project_work_page(project, None, 10).unwrap(), before);
    drop(store);
    assert_eq!(
        open_store(&directory)
            .project_work_page(project, None, 10)
            .unwrap(),
        before
    );
}
