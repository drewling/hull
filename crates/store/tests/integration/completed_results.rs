use hull_core::CreateWorkInput;
use hull_core::{
    Actor, ArtifactIntegrityCommitment, ArtifactRef, AttemptId, ContentHash, ProjectId,
    ProjectRelativePath, RunId, Scope, SeatId, TaskId, WorkEvidenceArtifactSelection,
};
use hull_store::{
    PROJECT_COMPLETED_WORK_PAGE_SIZE, Store, StoreError, WorkEvidenceArtifactPageAuthorization,
};

fn replace_indexed_outcome_evidence(
    connection: &rusqlite::Connection,
    task: TaskId,
    items: &[serde_json::Value],
) {
    let mut json = String::from("[");
    let mut index = Vec::new();
    for item in items {
        if json.len() > 1 {
            json.push(',');
        }
        let encoded = item.to_string();
        index.extend(u32::try_from(json.len()).unwrap().to_le_bytes());
        index.extend(u32::try_from(encoded.len()).unwrap().to_le_bytes());
        json.push_str(&encoded);
    }
    json.push(']');
    connection
        .execute(
            "UPDATE tasks SET outcome_evidence_json=?2,outcome_evidence_index=?3 WHERE id=?1",
            rusqlite::params![task.to_string(), json, index],
        )
        .unwrap();
}

#[test]
fn completed_results_prioritize_unaccepted_work_and_page_to_every_result() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(project, "Results", directory.path())
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    let tasks: Vec<_> = (0..7)
        .map(|index| {
            let task = TaskId::new();
            store
                .create_work(CreateWorkInput {
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    title: format!("Result {index}"),
                    outcome: "Done".into(),
                    done_condition: "Reviewed".into(),
                    owner,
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
    let evidence = vec![
        ArtifactRef {
            path: ProjectRelativePath::new("outputs/large.json").unwrap(),
            content_hash: ContentHash::sha256(b"raw artifact bytes"),
            media_type: Some("application/json".into()),
            integrity_commitment: Some(ArtifactIntegrityCommitment {
                version: 1,
                chunk_size_bytes: hull_core::WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES,
                total_bytes: u64::from(hull_core::WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES) * 2,
                merkle_root: ContentHash::sha256(b"merkle root"),
            }),
        },
        ArtifactRef {
            path: ProjectRelativePath::new("outputs/uncommitted.json").unwrap(),
            content_hash: ContentHash::sha256(b"uncommitted artifact"),
            media_type: Some("application/json".into()),
            integrity_commitment: None,
        },
        ArtifactRef {
            path: ProjectRelativePath::new("outputs/future.json").unwrap(),
            content_hash: ContentHash::sha256(b"future"),
            media_type: Some("application/json".into()),
            integrity_commitment: Some(ArtifactIntegrityCommitment {
                version: 2,
                chunk_size_bytes: hull_core::WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES,
                total_bytes: 1,
                merkle_root: ContentHash::sha256(b"future root"),
            }),
        },
    ];
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Result".into(),
            outcome: "Complete".into(),
            done_condition: "Recorded".into(),
            owner,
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
    assert_eq!(outcome.total_evidence, 3);
    let selection = WorkEvidenceArtifactSelection {
        project,
        task,
        outcome_revision: outcome.outcome_revision,
        evidence_index: 0,
    };
    let first = store
        .get_work_evidence_artifact_page_for_user(&[project], selection, None)
        .unwrap();
    let (returned_artifact, cursor) = match first {
        WorkEvidenceArtifactPageAuthorization::Page {
            artifact,
            byte_offset,
            next_cursor: Some(cursor),
        } => {
            assert_eq!(byte_offset, 0);
            (artifact, cursor)
        }
        other => panic!("expected first artifact page, got {other:?}"),
    };
    assert_eq!(returned_artifact, evidence[0]);
    let mut forged_cursor = cursor.clone();
    forged_cursor.byte_offset += 1;
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(&[project], selection, Some(forged_cursor)),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(&[project], selection, Some(cursor.clone())),
        Ok(WorkEvidenceArtifactPageAuthorization::Page {
            byte_offset: 65_536,
            next_cursor: None,
            ..
        })
    ));
    for (evidence_index, reason) in [
        (
            1,
            hull_core::WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment,
        ),
        (
            2,
            hull_core::WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion,
        ),
    ] {
        let selection = WorkEvidenceArtifactSelection {
            evidence_index,
            ..selection
        };
        assert_eq!(
            store
                .get_work_evidence_artifact_page_for_user(&[project], selection, None)
                .unwrap(),
            WorkEvidenceArtifactPageAuthorization::Unavailable(reason)
        );
    }
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(&[], selection, None),
        Err(StoreError::Work(hull_store::WorkErrorKind::NotAuthorized))
    ));
    let cross_project = WorkEvidenceArtifactSelection {
        project: foreign_project,
        evidence_index: 0,
        ..selection
    };
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(
            &[project, foreign_project],
            cross_project,
            None
        ),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
    let invalid_index = WorkEvidenceArtifactSelection {
        evidence_index: u64::MAX,
        ..selection
    };
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(&[project], invalid_index, None),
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
    replace_indexed_outcome_evidence(
        &connection,
        task,
        serde_json::json!(many).as_array().unwrap(),
    );
    let ninth = WorkEvidenceArtifactSelection {
        evidence_index: 8,
        ..selection
    };
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(&[project], ninth, None),
        Ok(WorkEvidenceArtifactPageAuthorization::Page { artifact, byte_offset: 0, .. })
            if artifact == many[8]
    ));
    connection
        .execute(
            "UPDATE tasks SET outcome_revision=outcome_revision+1 WHERE id=?1",
            [task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.get_work_evidence_artifact_page_for_user(&[project], selection, Some(cursor)),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let malformed = serde_json::json!([evidence[0], {"unexpected": true}]);
    replace_indexed_outcome_evidence(&connection, task, malformed.as_array().unwrap());
    let current = WorkEvidenceArtifactSelection {
        evidence_index: 1,
        outcome_revision: selection.outcome_revision + 1,
        ..selection
    };
    let error = store
        .get_work_evidence_artifact_page_for_user(&[project], current, None)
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
    reason = "This Store acceptance test covers bounded title and outcome pages, cursor scope/revision errors, and oversized evidence in one fixture."
)]
fn completed_result_and_task_title_are_explicitly_paged() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let title = "🧭".repeat(2_500);
    store
        .create_project(project, "Paged result", directory.path())
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: title.clone(),
            outcome: "Done".into(),
            done_condition: "Recorded".into(),
            owner,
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
    let evidence: Vec<_> = (0..9)
        .map(|index| hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new(format!("evidence/{index}.txt")).unwrap(),
            content_hash: hull_core::ContentHash::sha256(index.to_string().as_bytes()),
            media_type: Some("text/plain".into()),
            integrity_commitment: None,
        })
        .collect();
    store
        .declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            owner,
            "Initial result".into(),
            evidence.clone(),
        )
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    let extended_result = "🧭".repeat(2_500);
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE tasks SET outcome_result=?1 WHERE id=?2",
            rusqlite::params![extended_result, task.to_string()],
        )
        .unwrap();
    drop(connection);

    let summary = store.project_completed_work(project, 1, 0).unwrap();
    let summary = summary.first().unwrap();
    assert_eq!(summary.task, task);
    assert!(summary.task_revision > 0);
    assert_eq!(summary.title, title.chars().take(256).collect::<String>());
    assert!(summary.title_truncated);
    assert_eq!(summary.result_preview, Some("🧭".repeat(256)));
    assert!(summary.result_preview_has_more);
    assert!(summary.outcome_revision.is_some());

    let title_prefix = format!("{}é", "🧭".repeat(255));
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE tasks SET title=?2,outcome_result=?3 WHERE id=?1",
            rusqlite::params![task.to_string(), format!("{title_prefix}tail"), "A\0B"],
        )
        .unwrap();
    let mixed = store.project_completed_work(project, 1, 0).unwrap();
    assert_eq!(mixed[0].title, title_prefix);
    assert!(mixed[0].title_truncated);
    assert_eq!(mixed[0].result_preview.as_deref(), Some("A"));
    assert!(mixed[0].result_preview_has_more);
    connection
        .execute(
            "UPDATE tasks SET outcome_result=?2 WHERE id=?1",
            rusqlite::params![task.to_string(), "x".repeat(1_048_577)],
        )
        .unwrap();
    let large = store.project_completed_work(project, 1, 0).unwrap();
    assert_eq!(large[0].result_preview, Some("x".repeat(256)));
    assert!(large[0].result_preview_has_more);
    connection
        .execute(
            "UPDATE tasks SET title=?2,outcome_result=?3 WHERE id=?1",
            rusqlite::params![task.to_string(), title, extended_result],
        )
        .unwrap();
    drop(connection);

    assert!(matches!(
        store.get_project_task_title_page_for_user(&[], project, task, None),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::NotAuthorized
        ))
    ));

    let first_title = store
        .get_project_task_title_page_for_user(&[project], project, task, None)
        .unwrap();
    assert_eq!(first_title.task_revision, summary.task_revision);
    assert_eq!(first_title.title, "🧭".repeat(2_048));
    let stale_title_cursor = first_title.next_cursor.clone().unwrap();
    let invalid_title_cursor = hull_core::ProjectTaskTitleCursor {
        project,
        task,
        task_revision: first_title.task_revision,
        byte_offset: 1,
    };
    assert!(matches!(
        store.get_project_task_title_page_for_user(
            &[project],
            project,
            task,
            Some(invalid_title_cursor)
        ),
        Err(hull_store::StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor
        ))
    ));
    let mut wrong_title_project = stale_title_cursor.clone();
    wrong_title_project.project = ProjectId::new();
    assert!(matches!(
        store.get_project_task_title_page_for_user(
            &[project],
            project,
            task,
            Some(wrong_title_project)
        ),
        Err(hull_store::StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor
        ))
    ));
    let mut wrong_title_task = stale_title_cursor.clone();
    wrong_title_task.task = TaskId::new();
    assert!(matches!(
        store.get_project_task_title_page_for_user(
            &[project],
            project,
            task,
            Some(wrong_title_task)
        ),
        Err(hull_store::StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor
        ))
    ));
    let mut title = first_title.title;
    let mut cursor = first_title.next_cursor;
    while let Some(next_cursor) = cursor {
        let page = store
            .get_project_task_title_page_for_user(&[project], project, task, Some(next_cursor))
            .unwrap();
        title.push_str(&page.title);
        cursor = page.next_cursor;
    }
    assert_eq!(title, "🧭".repeat(2_500));

    let mixed_title = format!("{}🧭{}", "a".repeat(8_191), "b".repeat(300));
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE tasks SET title=?2 WHERE id=?1",
            rusqlite::params![task.to_string(), mixed_title],
        )
        .unwrap();
    drop(connection);
    let first = store
        .get_project_task_title_page_for_user(&[project], project, task, None)
        .unwrap();
    assert_eq!(first.title.len(), 8_191);
    let second = store
        .get_project_task_title_page_for_user(&[project], project, task, first.next_cursor.clone())
        .unwrap();
    assert_eq!(second.byte_offset, 8_191);
    assert_eq!(first.title + &second.title, mixed_title);

    let first_outcome = store
        .get_work_outcome_page_for_user(&[project], project, task, None)
        .unwrap()
        .unwrap();
    assert_eq!(first_outcome.source_task, task);
    assert_eq!(first_outcome.kind, hull_core::WorkOutcomeKind::Completion);
    assert_eq!(
        first_outcome.outcome_revision,
        summary.outcome_revision.unwrap()
    );
    assert_eq!(first_outcome.text, "🧭".repeat(2_048));
    assert!(first_outcome.text_has_more);
    assert_eq!(
        first_outcome.evidence,
        evidence.iter().take(8).cloned().collect::<Vec<_>>()
    );
    assert!(first_outcome.evidence_has_more);
    let next = first_outcome.next_cursor.clone().unwrap();
    let mut split_character = next.clone();
    split_character.text_offset = 1;
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, task, Some(split_character)),
        Err(hull_store::StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor
        ))
    ));
    let mut wrong_outcome_project = next.clone();
    wrong_outcome_project.project = ProjectId::new();
    assert!(matches!(
        store.get_work_outcome_page_for_user(
            &[project],
            project,
            task,
            Some(wrong_outcome_project)
        ),
        Err(hull_store::StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor
        ))
    ));
    let mut wrong_outcome_task = next.clone();
    wrong_outcome_task.task = TaskId::new();
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, task, Some(wrong_outcome_task)),
        Err(hull_store::StoreError::Read(
            hull_store::ReadErrorKind::InvalidCursor
        ))
    ));
    let mut changed_kind = next.clone();
    changed_kind.kind = hull_core::WorkOutcomeKind::Cancellation;
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, task, Some(changed_kind)),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let stale_outcome_cursor = next.clone();
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[], project, task, Some(next.clone())),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::NotAuthorized
        ))
    ));
    let second_outcome = store
        .get_work_outcome_page_for_user(&[project], project, task, Some(next))
        .unwrap()
        .unwrap();
    assert_eq!(second_outcome.text_offset, 8_192);
    assert_eq!(second_outcome.text, "🧭".repeat(452));
    assert!(!second_outcome.text_has_more);
    assert_eq!(second_outcome.evidence_offset, 8);
    assert_eq!(
        second_outcome.evidence,
        evidence.iter().skip(8).cloned().collect::<Vec<_>>()
    );
    assert!(!second_outcome.evidence_has_more);
    assert!(second_outcome.next_cursor.is_none());

    let mixed = format!("{}🧭{}", "a".repeat(8_191), "b".repeat(300));
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE tasks SET outcome_result=?2 WHERE id=?1",
            rusqlite::params![task.to_string(), mixed],
        )
        .unwrap();
    drop(connection);
    let first = store
        .get_work_outcome_page_for_user(&[project], project, task, None)
        .unwrap()
        .unwrap();
    assert_eq!(first.text.len(), 8_191);
    let second = store
        .get_work_outcome_page_for_user(&[project], project, task, first.next_cursor.clone())
        .unwrap()
        .unwrap();
    assert_eq!(second.text_offset, 8_191);
    assert_eq!(first.text + &second.text, mixed);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let large_evidence: Vec<_> = evidence
        .iter()
        .cloned()
        .map(|mut item| {
            item.media_type = Some("x".repeat(8_000));
            item
        })
        .collect();
    let oversized_evidence = serde_json::to_string(&large_evidence).unwrap();
    assert!(oversized_evidence.len() > 64 * 1024);
    replace_indexed_outcome_evidence(
        &connection,
        task,
        serde_json::json!(large_evidence).as_array().unwrap(),
    );
    drop(connection);
    assert_eq!(
        store.project_completed_work(project, 1, 0).unwrap().len(),
        1
    );
    let first = store
        .get_work_outcome_page_for_user(&[project], project, task, None)
        .unwrap()
        .unwrap();
    assert_eq!(first.evidence, large_evidence[..8]);
    let second = store
        .get_work_outcome_page_for_user(&[project], project, task, first.next_cursor)
        .unwrap()
        .unwrap();
    assert_eq!(second.evidence, large_evidence[8..]);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let mut malformed = serde_json::json!(large_evidence)
        .as_array()
        .unwrap()
        .clone();
    malformed[8] = serde_json::json!({});
    replace_indexed_outcome_evidence(&connection, task, &malformed);
    drop(connection);
    let first = store
        .get_work_outcome_page_for_user(&[project], project, task, None)
        .unwrap()
        .unwrap();
    let error = store
        .get_work_outcome_page_for_user(&[project], project, task, first.next_cursor)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        hull_store::StoreError::Persistence(hull_store::PersistenceError::MalformedRecord)
            .to_string()
    );

    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE tasks SET revision=revision+1,outcome_revision=outcome_revision+1 WHERE id=?1",
            [task.to_string()],
        )
        .unwrap();
    drop(connection);
    assert!(matches!(
        store.get_project_task_title_page_for_user(
            &[project],
            project,
            task,
            Some(stale_title_cursor)
        ),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(matches!(
        store.get_work_outcome_page_for_user(&[project], project, task, Some(stale_outcome_cursor)),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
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
        store.get_project_task_title_page_for_user(&[], project, task, None),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::NotAuthorized
        ))
    ));
    assert!(matches!(
        store.get_project_task_title_page_for_user(&[project], project, TaskId::new(), None),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::TaskNotFound
        ))
    ));
    assert!(matches!(
        store.get_project_task_title_page_for_user(&[project], project, foreign_task, None),
        Err(hull_store::StoreError::Project(
            hull_store::ProjectErrorKind::NotFound
        ))
    ));
}
