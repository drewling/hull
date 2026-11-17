use super::*;
use hull_core::{RunId, RunTarget, TaskId};
use hull_store::NewRun;

#[test]
fn admission_preserves_a_preexisting_task_when_its_seat_is_unavailable() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Project",
            &directory.path().join("project"),
        )
        .unwrap();
    drop(store);
    let (task, unavailable) = (TaskId::new(), SeatId::new());
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    connection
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
    drop(connection);
    let store = open_store(&directory);
    let before = store.project_work_page(project, None, 10).unwrap();
    let result = store.begin_run(&NewRun {
        id: RunId::new(),
        target: RunTarget::Project { project, task },
        seat: unavailable,
        route_id: "route".into(),
        model: "model".into(),
    });
    assert!(matches!(result, Err(StoreError::SeatNotFound)));
    assert_eq!(store.project_work_page(project, None, 10).unwrap(), before);
    drop(store);
    assert_eq!(
        open_store(&directory)
            .project_work_page(project, None, 10)
            .unwrap(),
        before
    );
}
