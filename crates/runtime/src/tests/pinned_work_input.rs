use crate::{Runtime, ShutdownMode};
use hull_core::{ContentBlock, ContentHash, Message, MessageId, ProjectId, Role};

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
