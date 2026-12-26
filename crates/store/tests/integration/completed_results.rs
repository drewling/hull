use crate::{create_project, create_work, seat, start_work, team};
use hull_core::{
    ArtifactRef, AttemptId, ContentHash, ProjectId, ProjectRelativePath, RunId, RunTarget, SeatId,
    TaskId, WorkEvidenceArtifactSelection,
};
use hull_store::{Store, StoreError};

fn complete(
    store: &Store,
    run: RunId,
    owner: SeatId,
    task: TaskId,
    evidence: &[ArtifactRef],
) -> Result<(), StoreError> {
    store
        .finish_run_completing_work(
            run,
            owner,
            AttemptId::FIRST,
            task,
            "Completed".into(),
            evidence,
            None,
        )
        .map(drop)
}

fn run_context(
    project: ProjectId,
    run: RunId,
    task: TaskId,
    owner: SeatId,
) -> hull_core::RunContext {
    hull_core::RunContext {
        run,
        owner,
        target: RunTarget::Project { project, task },
    }
}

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
fn project_home_artifact_pages_reauthorize_the_canonical_reference() {
    let (directory, store, project, owner) = team();
    let foreign_project = create_project(&store, directory.path());
    let reader = seat(&store, project, "Reader");
    let (task, run) = start_work(&store, project, owner);
    let evidence = vec![ArtifactRef {
        path: ProjectRelativePath::new("outputs/large.json").unwrap(),
        content_hash: ContentHash::sha256(b"raw artifact bytes"),
        media_type: Some("application/json".into()),
    }];
    complete(&store, run, owner, task, &evidence).unwrap();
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
    assert!(
        store
            .get_work_outcome_page_for_run_owner(
                &run_context(project, run, task, reader),
                AttemptId::FIRST,
                task,
                None,
            )
            .is_err()
    );
    let connection = crate::sql(&directory);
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
    let (directory, store, project, owner) = team();
    let (task, run) = start_work(&store, project, owner);
    let connection = crate::sql(&directory);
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
    let complete = || complete(&store, run, owner, task, &[]);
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
    assert!(complete().is_err());
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), recorded);
}

#[test]
fn outcome_page_rejects_a_declaration_for_a_different_source_task() {
    let (directory, store, project, owner) = team();
    let reader = seat(&store, project, "Reader");
    let other_task = create_work(&store, project, owner);
    let (reader_task, reader_run) = start_work(&store, project, reader);
    let (task, run) = start_work(&store, project, owner);
    complete(&store, run, owner, task, &[]).unwrap();
    let connection = crate::sql(&directory);
    connection
        .execute(
            "UPDATE tasks SET outcome_source_task_id=?1 WHERE id=?2",
            rusqlite::params![other_task.to_string(), task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, task, None),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::MalformedRecord
        ))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_run_owner(
            &run_context(project, reader_run, reader_task, reader),
            AttemptId::FIRST,
            task,
            None,
        ),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::MalformedRecord
        ))
    ));
}

#[test]
fn outcome_reads_distinguish_authorization_and_missing_tasks() {
    let (directory, store, project, owner) = team();
    let foreign_project = create_project(&store, directory.path());
    let foreign_owner = seat(&store, foreign_project, "Foreign worker");
    let task = create_work(&store, project, owner);
    let foreign_task = create_work(&store, foreign_project, foreign_owner);
    assert!(
        store
            .get_work_outcome_page_for_user(&[project], project, task, None)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[], project, task, None),
        Err(StoreError::Work(hull_store::WorkErrorKind::NotAuthorized))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, TaskId::new(), None),
        Err(StoreError::Work(hull_store::WorkErrorKind::TaskNotFound))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, foreign_task, None),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
}
