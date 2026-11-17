use hull_core::CreateWorkInput;
use hull_core::{Actor, AttemptId, CommandId, ProjectId, RunId, Scope, SeatId, TaskId};
use hull_store::{PROJECT_COMPLETED_WORK_PAGE_SIZE, Store};

#[test]
fn completed_results_prioritize_unaccepted_work_and_page_to_every_result() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Results", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Worker", "worker")
        .unwrap();
    let tasks: Vec<_> = (0..7)
        .map(|index| {
            let task = TaskId::new();
            store
                .create_work(CreateWorkInput {
                    command_id: CommandId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    title: format!("Result {index}"),
                    outcome: "Done".into(),
                    done_condition: "Reviewed".into(),
                    owner,
                    source_revision: None,
                })
                .unwrap();
            let run = RunId::new();
            store
                .begin_run(&hull_store::NewRun {
                    id: run,
                    target: hull_core::RunTarget::Project { project, task },
                    seat: owner,
                    route_id: "test".into(),
                    model: "test".into(),
                })
                .unwrap();
            store
                .declare_work_completed(
                    task,
                    run,
                    AttemptId::FIRST,
                    owner,
                    "Completed".into(),
                    Vec::new(),
                )
                .unwrap();
            store
                .finish_run(run, hull_core::RunState::Completed, owner, None)
                .unwrap();
            if index == 4 {
                assert_eq!(
                    store
                        .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE + 1, 0)
                        .unwrap()
                        .len(),
                    5
                );
            }
            task
        })
        .collect();
    assert_eq!(
        store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE + 1, 0)
            .unwrap()
            .len(),
        6
    );
    let first = store
        .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE, 0)
        .unwrap();
    assert_eq!(first.len(), 5);
    let accepted = first[0].task;
    store.accept_task(accepted, Actor::User).unwrap();
    let first = store
        .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE, 0)
        .unwrap();
    assert!(first.iter().all(|task| task.accepted_at.is_none()));
    let second = store
        .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE, first.len())
        .unwrap();
    assert_eq!(second.len(), 2);
    assert_eq!(second.last().unwrap().task, accepted);
    let mut observed: Vec<_> = first.iter().chain(&second).map(|task| task.task).collect();
    observed.sort();
    let mut expected = tasks;
    expected.sort();
    assert_eq!(observed, expected);
}

#[test]
fn completed_work_rejects_a_second_outcome_without_changing_the_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "Result", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Worker", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Result".into(),
            outcome: "Complete".into(),
            done_condition: "Result is recorded".into(),
            owner,
            source_revision: None,
        })
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "test".into(),
            model: "test".into(),
        })
        .unwrap();
    store
        .declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            owner,
            "Completed".into(),
            Vec::new(),
        )
        .unwrap();
    let recorded = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            owner,
            "Repeated completion".into(),
            Vec::new(),
        ),
        Err(hull_store::StoreError::WrongOwner)
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), recorded);
}
