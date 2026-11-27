use super::*;
use hull_core::{
    Actor, ArtifactRef, ContentBlock, ContentHash, CreateWorkInput, Message, MessageId,
    ProjectRelativePath, Role, RunId, RunTarget, TaskId, Timestamp, WorkExecutionInputV1,
};
use hull_store::{GenerateAdmissionOptions, NewRun, PendingMessage, StoreError};

#[test]
fn hull_sender_is_named_hull_in_project_and_host_messages() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let hull = store.hull_seat_id();
    let expected = ("Hull".to_owned(), "Hull".to_owned());
    assert_eq!(store.message_sender_label(None, hull).unwrap(), expected);
    assert_eq!(
        store
            .message_sender_label(Some(ProjectId::new()), hull)
            .unwrap(),
        expected
    );
}

#[test]
fn sender_frames_escape_legacy_project_controls_without_changing_labels() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, sender) = (ProjectId::new(), SeatId::new());
    let name = format!("{}\\literal", "猫".repeat(160));
    store
        .create_project(project, "Garden", &directory.path().join("garden"))
        .unwrap();
    store.create_seat(project, sender, &name, "worker").unwrap();
    let (host_frame, label) = store.message_sender_label(None, sender).unwrap();
    assert_eq!(host_frame, format!("{name} on Garden"));
    assert_eq!(label, name);
    let (local_frame, _) = store.message_sender_label(Some(project), sender).unwrap();
    assert_eq!(local_frame, format!("{name} (a teammate on this project)"));
    drop(store);
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE projects SET name=?1 WHERE id=?2",
            rusqlite::params!["Garden\0\n\u{7}\u{7f}old", project.to_string()],
        )
        .unwrap();
    drop(connection);
    let reopened = open_store(&directory);
    let (frame, label) = reopened.message_sender_label(None, sender).unwrap();
    assert_eq!(
        frame,
        format!(
            "{name} on Garden\\u{{0}}\\n\\u{{7}}\\u{{7f}}old (reply using project_id {project} and seat_id {sender})"
        )
    );
    assert_eq!(label, name);
    let (local, _) = reopened
        .message_sender_label(Some(project), sender)
        .unwrap();
    assert_eq!(
        local,
        format!(
            "{name} (a teammate on this project) (reply using project_id {project} and seat_id {sender})"
        )
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Verify sender and recipient authority and cancellation through one cross-project message."
)]
fn cross_project_pending_message_requires_a_live_owner_and_valid_target() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let source = ProjectId::new();
    let target = ProjectId::new();
    let sender = SeatId::new();
    let recipient = SeatId::new();
    let source_root = directory.path().join("source");
    let target_root = directory.path().join("target");
    store
        .create_project(source, "Source", &source_root)
        .unwrap();
    store
        .create_project(target, "Target", &target_root)
        .unwrap();
    store
        .create_seat(source, sender, "Sender", "worker")
        .unwrap();
    store
        .create_seat(target, recipient, "Recipient", "worker")
        .unwrap();
    let source_task = TaskId::new();
    store
        .create_task(source, source_task, "Send", sender)
        .unwrap();
    let new_run = |id| NewRun {
        id,
        target: RunTarget::Project {
            project: source,
            task: source_task,
        },
        seat: sender,
        route_id: "route".into(),
        model: "model".into(),
    };
    let run = RunId::new();
    store.begin_run(&new_run(run)).unwrap();
    let task = TaskId::new();
    let pending = PendingMessage {
        id: MessageId::new(),
        seat: recipient,
        work: Some((target, task)),
        from_seat: sender,
        text: "hello".into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    let work = CreateWorkInput {
        task,
        scope: Scope::of_project(target),
        title: "hello".into(),
        outcome: "hello".into(),
        done_condition: "Done".into(),
        owner: recipient,
    };
    let mut forged = pending.clone();
    forged.from_seat = recipient;
    assert!(
        store
            .insert_pending_message_for_run(&forged, Some(&work), None, (run, None))
            .is_err()
    );
    let mut wrong_target = pending.clone();
    wrong_target.seat = sender;
    assert!(
        store
            .insert_pending_message_for_run(&wrong_target, Some(&work), None, (run, None))
            .is_err()
    );
    store
        .finish_run(run, hull_core::RunState::Cancelled, sender, None)
        .unwrap();
    assert!(
        store
            .insert_pending_message_for_run(&pending, Some(&work), None, (run, None))
            .is_err()
    );
    assert!(store.pending_messages(Some(target)).unwrap().is_empty());
    assert!(store.work_snapshot(target, task, 1).is_err());
    let active = RunId::new();
    store.begin_run(&new_run(active)).unwrap();
    assert_eq!(
        store.unique_project_seat(target, "recipient").unwrap(),
        Some(recipient)
    );
    let rename = |seat, name: &str| {
        store
            .rename_seat(hull_core::RenameSeatInput {
                project: target,
                seat,
                name: name.into(),
                actor: Actor::User,
            })
            .unwrap()
    };
    rename(recipient, "Renamed");
    assert!(matches!(
        store.insert_pending_message_for_run(
            &pending,
            Some(&work),
            None,
            (active, Some("recipient"))
        ),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert!(store.pending_messages(Some(target)).unwrap().is_empty());
    assert!(store.work_snapshot(target, task, 1).is_err());
    rename(recipient, "Recipient");
    assert_eq!(
        store.unique_project_seat(target, "recipient").unwrap(),
        Some(recipient)
    );
    let duplicate = SeatId::new();
    store
        .create_seat(target, duplicate, "RECIPIENT", "worker")
        .unwrap();
    assert!(matches!(
        store.insert_pending_message_for_run(
            &pending,
            Some(&work),
            None,
            (active, Some("recipient"))
        ),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert!(store.pending_messages(Some(target)).unwrap().is_empty());
    assert!(store.work_snapshot(target, task, 1).is_err());
    rename(duplicate, "Other");
    store
        .insert_pending_message_for_run(&pending, Some(&work), None, (active, Some("recipient")))
        .unwrap();
    assert_eq!(store.pending_messages(Some(target)).unwrap(), vec![pending]);
}

#[test]
fn named_seat_lookup_uses_ascii_case_folding_without_unicode_folding() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Names", directory.path())
        .unwrap();
    store
        .create_seat(project, seat, "éCLAIR", "worker")
        .unwrap();
    assert_eq!(
        store.unique_project_seat(project, "éclair").unwrap(),
        Some(seat)
    );
    assert_eq!(store.unique_project_seat(project, "Éclair").unwrap(), None);
    let nul_seat = SeatId::new();
    store
        .create_seat(project, nul_seat, "A\0x", "worker")
        .unwrap();
    assert_eq!(
        store.unique_project_seat(project, "a\0x").unwrap(),
        Some(nul_seat)
    );
    assert_eq!(store.unique_project_seat(project, "a\0y").unwrap(), None);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The test follows rollback, rename, and repin behavior for pending messages."
)]
fn pending_work_pin_survives_sender_rename_and_rejects_repin() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let sender = SeatId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(project, "Pending", directory.path())
        .unwrap();
    for (id, name) in [(sender, "Sender"), (seat, "Recipient")] {
        store.create_seat(project, id, name, "worker").unwrap();
    }
    let pending = PendingMessage {
        id: MessageId::new(),
        seat,
        work: Some((project, task)),
        from_seat: sender,
        text: "do work".into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    let work = CreateWorkInput {
        task,
        scope: Scope::of_project(project),
        title: "do work".into(),
        outcome: "do work".into(),
        done_condition: "Done".into(),
        owner: seat,
    };
    let initial = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Sender (a teammate on this project):\n\ndo work".into(),
        }],
    );
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![initial.clone()],
    })
    .unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
        integrity_commitment: None,
    };
    let invalid = ArtifactRef {
        path: ProjectRelativePath::new(format!(
            "{}/work-execution-inputs/{task}.json",
            ProjectId::new()
        ))
        .unwrap(),
        ..artifact.clone()
    };
    assert!(
        store
            .insert_pending_message(&pending, Some(&work), Some(&invalid))
            .is_err()
    );
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
    assert!(store.work_snapshot(project, task, 1).is_err());
    let altered = ArtifactRef {
        content_hash: ContentHash::sha256(b"different"),
        ..artifact.clone()
    };
    assert!(
        store
            .insert_pending_message(&pending, Some(&work), Some(&altered))
            .is_err()
    );
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
    assert!(store.work_snapshot(project, task, 1).is_err());
    let forged = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![initial.clone().with_sender_label("Impostor".into())],
    })
    .unwrap();
    let forged = ArtifactRef {
        content_hash: ContentHash::sha256(&forged),
        ..artifact.clone()
    };
    assert!(
        store
            .insert_pending_message(&pending, Some(&work), Some(&forged))
            .is_err()
    );
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
    assert!(store.work_snapshot(project, task, 1).is_err());
    store
        .insert_pending_message(&pending, Some(&work), Some(&artifact))
        .unwrap();
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(artifact.clone())
    );
    let run = NewRun {
        id: RunId::new(),
        target: RunTarget::Project { project, task },
        seat,
        route_id: "route".into(),
        model: "model".into(),
    };
    let admission = || {
        store.admit_generate(
            &run,
            GenerateAdmissionOptions {
                initial_user_turn: Some(&initial),
                pending_message: Some(&pending),
                ..Default::default()
            },
        )
    };
    store
        .rename_seat(hull_core::RenameSeatInput {
            project,
            seat: sender,
            name: "Renamed".into(),
            actor: Actor::User,
        })
        .unwrap();
    admission().unwrap();
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
    assert_eq!(
        store.transcripts_for_run(run.id).unwrap()[0].message,
        initial
    );
    let other_task = TaskId::new();
    let other_pending = PendingMessage {
        id: MessageId::new(),
        work: Some((project, other_task)),
        ..pending
    };
    let other_work = CreateWorkInput {
        task: other_task,
        ..work
    };
    let other_initial = Message::new(
        other_pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Renamed (a teammate on this project):\n\ndo work".into(),
        }],
    );
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![other_initial.clone()],
    })
    .unwrap();
    let other_artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!(
            "{project}/work-execution-inputs/{other_task}.json"
        ))
        .unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
        integrity_commitment: None,
    };
    store
        .insert_pending_message(&other_pending, Some(&other_work), Some(&other_artifact))
        .unwrap();
    let other_run = NewRun {
        id: RunId::new(),
        target: RunTarget::Project {
            project,
            task: other_task,
        },
        ..run
    };
    store
        .set_work_execution_input(project, other_task, 1, &other_artifact)
        .unwrap();
    assert!(matches!(
        store.admit_generate(
            &other_run,
            GenerateAdmissionOptions {
                initial_user_turn: Some(&other_initial),
                pending_message: Some(&other_pending),
                ..Default::default()
            }
        ),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![other_pending]
    );
    assert!(
        store
            .run_record(Some(project), other_run.id)
            .unwrap()
            .is_none()
    );
}
