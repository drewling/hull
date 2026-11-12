use hull_core::CreateWorkInput;
use hull_core::{
    CommandId, CreateMissionInput, CreateSliceInput, EventCursor, MissionId, ProjectId, RunId,
    Scope, SeatId, SliceId, TaskId,
};
use hull_store::{
    MAX_WORK_OUTCOME_EVIDENCE_REFS, MAX_WORK_OUTCOME_PAYLOAD_BYTES, Store, StoreError,
};
use tempfile::TempDir;

fn database(directory: &TempDir) -> std::path::PathBuf {
    directory.path().join("hull.sqlite3")
}

fn create_project_and_owner(store: &Store) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Workflow project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    (project, owner)
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> TaskId {
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Implement a feature".to_owned(),
            outcome: "Feature is usable".to_owned(),
            done_condition: "Public behavior is verified".to_owned(),
            owner,
            source_revision: None,
        })
        .unwrap();
    task
}

#[test]
fn snapshot_rejects_oversized_persisted_outcome_evidence() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    let actor = serde_json::to_string(&hull_core::Actor::User).unwrap();

    for cancellation in [false, true] {
        let task = create_work(&store, project, owner);
        if cancellation {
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
            connection.execute(
                "UPDATE tasks SET cancellation_revision=1,cancellation_reason='cancelled',cancellation_actor_json=?2,cancellation_declared_at='2026-01-01T00:00:00Z',cancellation_source_task_id=?1,cancellation_source_run_id=?3,cancellation_source_attempt=1,cancellation_evidence_json='[]' WHERE id=?1",
                rusqlite::params![task.to_string(), actor, run.to_string()],
            ).unwrap();
        } else {
            connection.execute(
                "UPDATE tasks SET outcome_revision=1,outcome_result='done',outcome_actor_json=?2,outcome_declared_at='2026-01-01T00:00:00Z',outcome_source_task_id=?1,outcome_evidence_json='[]' WHERE id=?1",
                rusqlite::params![task.to_string(), actor],
            ).unwrap();
        }
        let snapshot = store.work_snapshot(project, task, 10).unwrap();
        assert_eq!(snapshot.cancellation.is_some(), cancellation);
        assert_eq!(snapshot.completion.is_some(), !cancellation);

        for evidence in [
            format!("[\"{}\"]", "x".repeat(MAX_WORK_OUTCOME_PAYLOAD_BYTES)),
            format!(
                "[{}]",
                vec!["null"; MAX_WORK_OUTCOME_EVIDENCE_REFS + 1].join(",")
            ),
        ] {
            let sql = if cancellation {
                "UPDATE tasks SET cancellation_evidence_json=?2 WHERE id=?1"
            } else {
                "UPDATE tasks SET outcome_evidence_json=?2 WHERE id=?1"
            };
            connection
                .execute(sql, rusqlite::params![task.to_string(), evidence])
                .unwrap();
            assert!(matches!(
                store.work_snapshot(project, task, 10),
                Err(StoreError::LimitExceeded)
            ));
        }
    }
}

#[test]
fn project_mission_slice_work_snapshot_survives_reopen() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let project = ProjectId::new();
    let owner = SeatId::new();
    let mission = MissionId::new();
    let slice = SliceId::new();
    let task = TaskId::new();
    let work_command = CommandId::new();
    let create_work = CreateWorkInput {
        command_id: work_command,
        task,
        scope: Scope::new(project, Some(mission), Some(slice)).unwrap(),
        title: "Scoped task".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done condition".to_owned(),
        owner,
        source_revision: None,
    };

    let store = Store::open(&path).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    store
        .create_mission(CreateMissionInput {
            command_id: CommandId::new(),
            project,
            mission,
            name: "Mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    store
        .create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(mission), None).unwrap(),
            slice,
            name: "Slice".to_owned(),
        })
        .unwrap();
    store.create_work(create_work).unwrap();
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.scope.mission(), Some(mission));
    assert_eq!(snapshot.scope.slice(), Some(slice));
    assert_eq!(snapshot.task, task);
    assert_eq!(snapshot.owner, owner);
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let reopened_snapshot = reopened.work_snapshot(project, task, 10).unwrap();
    assert_eq!(reopened_snapshot.scope.mission(), Some(mission));
    assert_eq!(reopened_snapshot.scope.slice(), Some(slice));
    assert_eq!(reopened_snapshot.task, task);
    assert_eq!(reopened_snapshot.owner, owner);
    assert!(matches!(
        reopened.work_snapshot(project, task, 0),
        Err(StoreError::LimitExceeded)
    ));
    let events = reopened
        .events_after(project, EventCursor::ZERO, 50)
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::TaskCreated { task: event_task, .. } if event_task == task
    )));
}

#[test]
fn foreign_scope_and_owner_rejections_leave_no_work_events() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let other_project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            other_project,
            "Other",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let before = store
        .events_after(project, EventCursor::ZERO, 50)
        .unwrap()
        .events
        .len();
    let task = TaskId::new();
    let result = store.create_work(CreateWorkInput {
        command_id: CommandId::new(),
        task,
        scope: Scope::new(other_project, None, None).unwrap(),
        title: "Foreign".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done".to_owned(),
        owner,
        source_revision: None,
    });
    assert!(result.is_err());
    assert_eq!(
        store
            .events_after(project, EventCursor::ZERO, 50)
            .unwrap()
            .events
            .len(),
        before
    );
    assert!(store.work_snapshot(project, task, 10).is_err());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The workflow proves a blocked obligation prevents run admission through the public Store API."
)]
fn blocker_gates_run_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let task = create_work(&store, project, owner);
    store
        .set_task_blocked(
            CommandId::new(),
            task,
            owner,
            Some("Awaiting input".to_owned()),
        )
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
        Err(StoreError::WorkBlocked)
    ));

    let admission_events = store.events_after(project, EventCursor::ZERO, 50).unwrap();
    let generated = store.admit_generate(
        CommandId::new(),
        &new_run,
        hull_store::GenerateAdmissionOptions::default(),
    );
    assert!(matches!(generated, Err(StoreError::WorkBlocked)));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 50).unwrap(),
        admission_events
    );
    assert!(matches!(
        store.transcript_page(Some(project), run, None, 1, 1024),
        Err(StoreError::RunNotFound)
    ));

    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
    let unblocked = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(unblocked.blocked_reason, None);

    store.begin_run(&new_run).unwrap();
    store
        .set_task_blocked(
            CommandId::new(),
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
        Err(StoreError::WorkBlocked)
    ));
    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
}
