use hull_core::CreateWorkInput;
use hull_core::{
    ArtifactRef, AttemptId, ContentHash, ProjectId, ProjectRelativePath, RunId, Scope, SeatId,
    TaskId, WorkEvidenceArtifactSelection,
};
use hull_store::{Store, StoreError};

fn replace_outcome_evidence(
    connection: &rusqlite::Connection,
    task: TaskId,
    items: &[serde_json::Value],
) {
    connection
        .execute(
            "DELETE FROM task_outcome_evidence WHERE task_id=?1 AND kind='completion'",
            [task.to_string()],
        )
        .unwrap();
    for (ordinal, item) in items.iter().enumerate() {
        connection
            .execute(
                "INSERT INTO task_outcome_evidence(task_id,kind,ordinal,artifact_json) VALUES(?1,'completion',?2,?3)",
                rusqlite::params![task.to_string(), i64::try_from(ordinal).unwrap(), item.to_string()],
            )
            .unwrap();
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "This Store acceptance test covers canonical evidence selection, scoped cursors, missing-commitment behavior, and run-owner separation."
)]
fn project_home_artifact_pages_reauthorize_the_canonical_reference() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let foreign_project = ProjectId::new();
    let owner = SeatId::new();
    let reader = SeatId::new();
    let task = TaskId::new();
    let project_root = directory.path().join("project");
    let foreign_root = directory.path().join("foreign");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&foreign_root).unwrap();
    store
        .create_project(project, "Artifact pages", &project_root)
        .unwrap();
    store
        .create_project(foreign_project, "Foreign", &foreign_root)
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    store
        .create_seat(project, reader, "Reader", "worker")
        .unwrap();
    let evidence = vec![ArtifactRef {
        path: ProjectRelativePath::new("outputs/large.json").unwrap(),
        content_hash: ContentHash::sha256(b"raw artifact bytes"),
        media_type: Some("application/json".into()),
    }];
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Result".into(),
            outcome: "Complete".into(),
            done_condition: "Recorded".into(),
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
            evidence.clone(),
        )
        .unwrap();
    let outcome = store
        .get_work_outcome_page_for_user(&[project], project, task, None)
        .unwrap()
        .unwrap();
    assert_eq!(outcome.total_evidence, 1);
    let selection = WorkEvidenceArtifactSelection {
        project,
        task,
        outcome_revision: outcome.outcome_revision,
        evidence_index: 0,
    };
    assert_eq!(
        store
            .get_work_evidence_artifact_for_user(&[project], selection)
            .unwrap(),
        evidence[0]
    );
    assert!(matches!(
        store.get_work_evidence_artifact_for_user(&[], selection),
        Err(StoreError::Work(hull_store::WorkErrorKind::NotAuthorized))
    ));
    let cross_project = WorkEvidenceArtifactSelection {
        project: foreign_project,
        evidence_index: 0,
        ..selection
    };
    assert!(matches!(
        store.get_work_evidence_artifact_for_user(&[project, foreign_project], cross_project),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
    let invalid_index = WorkEvidenceArtifactSelection {
        evidence_index: u64::MAX,
        ..selection
    };
    assert!(matches!(
        store.get_work_evidence_artifact_for_user(&[project], invalid_index),
        Err(StoreError::Work(
            hull_store::WorkErrorKind::EvidenceMismatch
        ))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_run_owner(
            &hull_core::RunContext {
                run,
                owner: reader,
                target: hull_core::RunTarget::Project { project, task },
            },
            AttemptId::FIRST,
            task,
            None,
        ),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    let connection = rusqlite::Connection::open(&database).unwrap();
    let mut many = vec![evidence[0].clone(); 9];
    many[8].path = ProjectRelativePath::new("outputs/ninth.json").unwrap();
    replace_outcome_evidence(
        &connection,
        task,
        serde_json::json!(many).as_array().unwrap(),
    );
    let ninth = WorkEvidenceArtifactSelection {
        evidence_index: 8,
        ..selection
    };
    assert_eq!(
        store
            .get_work_evidence_artifact_for_user(&[project], ninth)
            .unwrap(),
        many[8]
    );
    connection
        .execute(
            "UPDATE tasks SET outcome_revision=outcome_revision+1 WHERE id=?1",
            [task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.get_work_evidence_artifact_for_user(&[project], selection),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let malformed = serde_json::json!([evidence[0], {"unexpected": true}]);
    replace_outcome_evidence(&connection, task, malformed.as_array().unwrap());
    let current = WorkEvidenceArtifactSelection {
        evidence_index: 1,
        outcome_revision: selection.outcome_revision + 1,
        ..selection
    };
    let error = store
        .get_work_evidence_artifact_for_user(&[project], current)
        .unwrap_err();
    assert!(error.is_kind(&StoreError::Persistence(
        hull_store::PersistenceError::MalformedRecord
    )));
}

#[test]
fn work_completion_rolls_back_on_activity_failure_and_rejects_a_second_outcome() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(project, "Result", directory.path())
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Result".into(),
            outcome: "Complete".into(),
            done_condition: "Result is recorded".into(),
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
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_activity BEFORE INSERT ON activity
             BEGIN SELECT RAISE(ABORT, 'test activity failure'); END;",
        )
        .unwrap();
    let read_revision = || {
        connection
            .query_row(
                "SELECT revision FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    let revision = read_revision();
    let before = store.work_snapshot(project, task, 10).unwrap();
    let complete = || {
        store.declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            owner,
            "Completed".into(),
            Vec::new(),
        )
    };
    let error = complete().unwrap_err();
    assert!(format!("{error:?}").contains("test activity failure"));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(read_revision(), revision);
    connection
        .execute_batch("DROP TRIGGER fail_activity")
        .unwrap();
    complete().unwrap();
    let recorded = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(
        recorded.completion.as_ref().unwrap().revision,
        u64::try_from(revision + 1).unwrap(),
    );
    assert!(matches!(
        store.declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            owner,
            "Repeated completion".into(),
            Vec::new(),
        ),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::WrongOwner
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), recorded);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "This Store regression test verifies source-task binding for both user and live run-owner reads."
)]
fn outcome_page_rejects_a_declaration_for_a_different_source_task() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let other_task = TaskId::new();
    store
        .create_project(project, "Source binding", directory.path())
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    let reader = SeatId::new();
    store
        .create_seat(project, reader, "Reader", "worker")
        .unwrap();
    for (id, title) in [(task, "Task"), (other_task, "Other task")] {
        store
            .create_work(CreateWorkInput {
                task: id,
                scope: Scope::new(project, None, None).unwrap(),
                title: title.into(),
                outcome: "Done".into(),
                done_condition: "Recorded".into(),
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
    }
    let reader_task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            task: reader_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Reader task".into(),
            outcome: "Read".into(),
            done_condition: "Outcome is read".into(),
            owner: reader,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .unwrap();
    let reader_run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: reader_run,
            target: hull_core::RunTarget::Project {
                project,
                task: reader_task,
            },
            seat: reader,
            route_id: "test".into(),
            model: "test".into(),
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
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE tasks SET outcome_source_task_id=?1 WHERE id=?2",
            rusqlite::params![other_task.to_string(), task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, task, None),
        Err(hull_store::StoreError::Persistence(
            hull_store::PersistenceError::MalformedRecord
        ))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_run_owner(
            &hull_core::RunContext {
                run: reader_run,
                owner: reader,
                target: hull_core::RunTarget::Project {
                    project,
                    task: reader_task,
                },
            },
            AttemptId::FIRST,
            task,
            None,
        ),
        Err(hull_store::StoreError::Persistence(
            hull_store::PersistenceError::MalformedRecord
        ))
    ));
}

#[test]
fn outcome_and_title_reads_distinguish_authorization_and_missing_tasks() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let foreign_project = ProjectId::new();
    let owner = SeatId::new();
    let foreign_owner = SeatId::new();
    let task = TaskId::new();
    let foreign_task = TaskId::new();
    let project_root = directory.path().join("project");
    let foreign_root = directory.path().join("foreign");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&foreign_root).unwrap();
    store
        .create_project(project, "Read scope", &project_root)
        .unwrap();
    store
        .create_project(foreign_project, "Foreign", &foreign_root)
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    store
        .create_seat(foreign_project, foreign_owner, "Foreign worker", "worker")
        .unwrap();
    for (project_id, seat, id, title) in [
        (project, owner, task, "Task without result"),
        (foreign_project, foreign_owner, foreign_task, "Foreign task"),
    ] {
        store
            .create_work(CreateWorkInput {
                task: id,
                scope: Scope::new(project_id, None, None).unwrap(),
                title: title.into(),
                outcome: "Done".into(),
                done_condition: "Recorded".into(),
                owner: seat,
                input: vec![hull_core::Message::new(
                    hull_core::MessageId::new(),
                    hull_core::Role::User,
                    vec![hull_core::ContentBlock::Text {
                        text: "Do the requested work.".into(),
                    }],
                )],
            })
            .unwrap();
    }
    assert!(
        store
            .get_work_outcome_page_for_user(&[project], project, task, None)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[], project, task, None),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::NotAuthorized
        ))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, TaskId::new(), None),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::TaskNotFound
        ))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, foreign_task, None),
        Err(hull_store::StoreError::Project(
            hull_store::ProjectErrorKind::NotFound
        ))
    ));
    assert!(matches!(
        store.get_project_task_title_for_user(&[], project, task),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::NotAuthorized
        ))
    ));
    assert!(matches!(
        store.get_project_task_title_for_user(&[project], project, TaskId::new()),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::TaskNotFound
        ))
    ));
    assert!(matches!(
        store.get_project_task_title_for_user(&[project], project, foreign_task),
        Err(hull_store::StoreError::Project(
            hull_store::ProjectErrorKind::NotFound
        ))
    ));
}
