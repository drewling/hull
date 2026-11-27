use hull_core::CreateWorkInput;
use hull_core::{
    CreateMissionInput, CreateSliceInput, MissionId, ProjectId, RunId, Scope, SeatId, SliceId,
    TaskId,
};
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
        })
        .unwrap();
    task
}

#[test]
fn snapshot_reads_large_persisted_outcome_evidence() {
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

        let evidence = (0..600)
            .map(|index| hull_core::ArtifactRef {
                path: hull_core::ProjectRelativePath::new(format!("item-{index}.txt")).unwrap(),
                content_hash: hull_core::ContentHash::sha256(b"evidence"),
                media_type: Some("text/plain".into()),
                integrity_commitment: None,
            })
            .collect::<Vec<_>>();
        let encoded = serde_json::to_string(&evidence).unwrap();
        assert!(encoded.len() > 64 * 1024);
        let sql = if cancellation {
            "UPDATE tasks SET cancellation_evidence_json=?2 WHERE id=?1"
        } else {
            "UPDATE tasks SET outcome_evidence_json=?2 WHERE id=?1"
        };
        connection
            .execute(sql, rusqlite::params![task.to_string(), encoded])
            .unwrap();
        let snapshot = store.work_snapshot(project, task, 10).unwrap();
        let recorded = if cancellation {
            snapshot.cancellation.unwrap().evidence
        } else {
            snapshot.completion.unwrap().evidence
        };
        assert_eq!(recorded, evidence);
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
    let create_work = CreateWorkInput {
        task,
        scope: Scope::new(project, Some(mission), Some(slice)).unwrap(),
        title: "Scoped task".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done condition".to_owned(),
        owner,
    };

    let store = Store::open(&path).unwrap();
    store
        .create_project(project, "Project", std::path::Path::new("/project"))
        .unwrap();
    store
        .create_seat(project, owner, "Owner", "worker")
        .unwrap();
    store
        .create_mission(CreateMissionInput {
            project,
            mission,
            name: "Mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    store
        .create_slice(CreateSliceInput {
            parent: Scope::new(project, Some(mission), None).unwrap(),
            slice,
            name: "Slice".to_owned(),
        })
        .unwrap();
    let mut invalid = create_work.clone();
    invalid.scope = Scope::new(project, Some(MissionId::new()), Some(slice)).unwrap();
    assert!(matches!(
        store.create_work(invalid.clone()),
        Err(StoreError::Work(hull_store::WorkErrorKind::MissionNotFound))
    ));
    invalid.scope = Scope::new(project, Some(mission), Some(SliceId::new())).unwrap();
    assert!(matches!(
        store.create_work(invalid),
        Err(StoreError::Work(hull_store::WorkErrorKind::SliceNotFound))
    ));
    assert!(matches!(
        store.work_snapshot(project, task, 10),
        Err(StoreError::Work(hull_store::WorkErrorKind::NotFound))
    ));
    store.create_work(create_work.clone()).unwrap();
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    let mut duplicate = create_work;
    duplicate.title = "Must not replace original work".to_owned();
    assert!(matches!(
        store.create_work(duplicate),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::Sqlite(_)
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), snapshot);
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
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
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
