use super::{image_artifacts, write_artifact};
use crate::RuntimeError;
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, Role,
    ToolCallId, ToolOutcome, ToolResult,
};
use std::{error::Error, fs};

#[tokio::test]
async fn internal_system_messages_remain_in_persisted_transcript_pages() {
    use hull_core::{AttemptId, RunId, RunState, RunTarget, SeatId};
    use hull_store::NewRun;

    let root = tempfile::tempdir().unwrap();
    let runtime = crate::Runtime::open_local(root.path()).await.unwrap();
    let run = RunId::new();
    let seat = runtime.hull_seat_id();
    runtime
        .store_call(move |store| {
            store.begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat,
                route_id: "fixture".into(),
                model: "fixture".into(),
            })
        })
        .await
        .unwrap();
    let system = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Internal system prompt".into(),
        }],
    );
    runtime
        .persist_transcript(run, AttemptId::FIRST, system.clone())
        .await
        .unwrap();
    runtime
        .store_call(move |store| store.finish_run(run, RunState::Completed, seat, None))
        .await
        .unwrap();
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let runtime = crate::Runtime::open_local(root.path()).await.unwrap();
    let page = runtime
        .transcript_content_page(None, run, None, 16, 4096)
        .await
        .unwrap();
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(page.blocks[0].message, system);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[test]
fn image_artifact_evidence_ignores_assistant_authored_refs() {
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("outputs/diagram.png").unwrap(),
        content_hash: ContentHash::sha256(b"image"),
        media_type: Some("image/png".to_owned()),
        integrity_commitment: None,
    };
    let assistant = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Image {
            artifact: artifact.clone(),
        }],
    );
    assert_eq!(image_artifacts(&[assistant]), Vec::<ArtifactRef>::new());

    let tool = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            ToolOutcome::Success {
                content: vec![ContentBlock::Image {
                    artifact: artifact.clone(),
                }],
            },
        ))],
    );
    assert_eq!(image_artifacts(&[tool]), vec![artifact]);
}

#[tokio::test]
async fn image_attachment_is_verified_before_provider_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::tests::test_runtime(directory.path());
    let bytes = b"\x89PNG\r\n\x1a\nimage".to_vec();
    let artifact = runtime
        .write_image_attachment(bytes.clone(), "image/png".into())
        .await
        .unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Image {
            artifact: artifact.clone(),
        }],
    );
    assert_eq!(
        runtime
            .load_image_attachments(std::slice::from_ref(&message))
            .await
            .unwrap(),
        vec![(artifact.clone(), bytes)]
    );
    fs::write(
        directory
            .path()
            .join("artifacts")
            .join(artifact.path.as_str()),
        b"changed",
    )
    .unwrap();
    assert!(runtime.load_image_attachments(&[message]).await.is_err());
    let jpeg = vec![0xff, 0xd8, 0xff, 0];
    let artifact = runtime
        .write_image_attachment(jpeg.clone(), "image/jpeg".into())
        .await
        .unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Image {
            artifact: artifact.clone(),
        }],
    );
    assert_eq!(
        runtime.load_image_attachments(&[message]).await.unwrap(),
        vec![(artifact, jpeg)]
    );
    assert!(
        runtime
            .write_image_attachment(b"not png".to_vec(), "image/png".into())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn file_attachment_preserves_and_verifies_original_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::tests::test_runtime(directory.path());
    let bytes = b"document\0bytes".to_vec();
    let artifact = runtime.write_file_attachment(bytes.clone()).await.unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::File {
            artifact: artifact.clone(),
            name: "notes.bin".into(),
        }],
    );
    assert_eq!(
        runtime
            .load_image_attachments(std::slice::from_ref(&message))
            .await
            .unwrap(),
        vec![(artifact.clone(), bytes)]
    );
    fs::write(
        directory
            .path()
            .join("artifacts")
            .join(artifact.path.as_str()),
        b"changed",
    )
    .unwrap();
    assert!(runtime.load_image_attachments(&[message]).await.is_err());
    let error = runtime
        .write_file_attachment(vec![0; 5 * 1024 * 1024 + 1])
        .await
        .unwrap_err();
    assert!(matches!(error, RuntimeError::FileTooLarge));
    assert_eq!(
        error.to_string(),
        "File exceeds 5 MiB. Choose a smaller file."
    );
}

#[test]
fn artifact_io_failure_retains_source_and_public_message() {
    let directory = tempfile::tempdir().unwrap();
    let parent_file = directory.path().join("not-a-directory");
    fs::write(&parent_file, b"file").unwrap();

    let error = write_artifact(&parent_file.join("artifact.json"), b"payload").unwrap_err();

    assert_eq!(
        error.to_string(),
        "provider stream output could not be durably written"
    );
    assert!(
        Error::source(&error)
            .and_then(|source| source.downcast_ref::<std::io::Error>())
            .is_some()
    );
}

#[test]
fn artifact_write_is_idempotent_for_same_bytes_and_rejects_different_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("transcript.json");
    write_artifact(&path, b"first").unwrap();
    write_artifact(&path, b"first").unwrap();

    let error = write_artifact(&path, b"second").unwrap_err();

    assert!(matches!(error, RuntimeError::ArtifactWrite));
    assert_eq!(fs::read(path).unwrap(), b"first");
}
