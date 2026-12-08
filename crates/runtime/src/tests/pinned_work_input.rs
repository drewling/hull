use crate::{Runtime, ShutdownMode};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath,
    Role, TaskId, WorkExecutionInputV1,
};

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The test verifies all three artifacts and the durable pin after competing writes."
)]
async fn concurrent_work_input_writes_preserve_the_existing_pinned_artifact() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    let task = hull_core::TaskId::new();
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: lead,
        work: Some((project, task)),
        from_seat: runtime.hull_seat_id(),
        text: "original".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    let original = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Hull (send_message to \"Hull\" to reach it):\n\noriginal".into(),
        }],
    )
    .with_sender_label("Hull".into());
    let pin = runtime
        .write_task_execution_input_artifact(project, task, vec![original.clone()])
        .await
        .unwrap();
    let work = hull_core::CreateWorkInput {
        task,
        scope: hull_core::Scope::of_project(project),
        title: "original".into(),
        outcome: "original".into(),
        done_condition: "Done".into(),
        owner: lead,
    };
    let pinned = pin.clone();
    runtime
        .store_call(move |store| store.insert_pending_message(&pending, Some(&work), Some(&pinned)))
        .await
        .unwrap();
    let first = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "first".into(),
        }],
    );
    let second = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "second".into(),
        }],
    );
    let (first, second) = tokio::join!(
        runtime.write_task_execution_input_artifact(project, task, vec![first]),
        runtime.write_task_execution_input_artifact(project, task, vec![second]),
    );
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_ne!(first.path, second.path);
    assert_ne!(first.path, pin.path);
    assert_ne!(second.path, pin.path);
    for artifact in [&pin, &first, &second] {
        let bytes =
            std::fs::read(root.path().join("artifacts").join(artifact.path.as_str())).unwrap();
        assert_eq!(ContentHash::sha256(&bytes), artifact.content_hash);
    }
    assert_eq!(
        runtime
            .task_execution_input(project, task)
            .await
            .unwrap()
            .messages,
        vec![original]
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_pinned_version_two_input_is_invalid_without_removing_the_pin() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    let task = TaskId::new();
    let pending_id = MessageId::new();
    let valid_message = Message::new(
        pending_id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Hull (send_message to \"Hull\" to reach it):\n\ncurrent input"
                .into(),
        }],
    )
    .with_sender_label("Hull".into());
    let valid = runtime
        .write_task_execution_input_artifact(project, task, vec![valid_message])
        .await
        .unwrap();
    let pending = hull_store::PendingMessage {
        id: pending_id,
        seat: lead,
        work: Some((project, task)),
        from_seat: runtime.hull_seat_id(),
        text: "current input".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    let work = hull_core::CreateWorkInput {
        task,
        scope: hull_core::Scope::of_project(project),
        title: "Work".into(),
        outcome: "Complete work".into(),
        done_condition: "Done".into(),
        owner: lead,
    };
    runtime
        .store_call(move |store| store.insert_pending_message(&pending, Some(&work), Some(&valid)))
        .await
        .unwrap();
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 2,
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "older input".into(),
            }],
        )],
    })
    .unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/input-v2.json")).unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
    };
    let path = root.path().join("artifacts").join(artifact.path.as_str());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    let pinned = artifact.clone();
    runtime
        .store_call(move |store| store.set_work_execution_input(project, task, 1, &pinned))
        .await
        .unwrap();

    assert!(matches!(
        runtime.task_execution_input(project, task).await,
        Err(crate::RuntimeError::InvalidWorkExecutionInput)
    ));
    assert_eq!(
        runtime
            .work_snapshot(project, task, 1)
            .await
            .unwrap()
            .execution_input
            .unwrap()
            .artifact,
        artifact
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
