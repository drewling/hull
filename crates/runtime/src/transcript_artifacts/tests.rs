use super::{image_artifacts, write_artifact};
use crate::RuntimeError;
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, Role,
    ToolCallId, ToolOutcome, ToolResult,
};
use std::fs;

#[test]
fn image_artifact_evidence_ignores_assistant_authored_refs() {
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("outputs/diagram.png").unwrap(),
        content_hash: ContentHash::sha256(b"image"),
        media_type: Some("image/png".to_owned()),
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
            .load_image_attachments(std::slice::from_ref(&message), &[])
            .await
            .unwrap(),
        vec![(artifact.clone(), bytes.into())]
    );
    fs::write(
        directory
            .path()
            .join("artifacts")
            .join(artifact.path.as_str()),
        b"changed",
    )
    .unwrap();
    assert!(
        runtime
            .load_image_attachments(&[message], &[])
            .await
            .is_err()
    );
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
        runtime
            .load_image_attachments(&[message], &[])
            .await
            .unwrap(),
        vec![(artifact, jpeg.into())]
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
    assert_eq!(
        artifact.media_type.as_deref(),
        Some("application/octet-stream")
    );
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
            .load_image_attachments(std::slice::from_ref(&message), &[])
            .await
            .unwrap(),
        vec![(artifact.clone(), bytes.into())]
    );
    fs::write(
        directory
            .path()
            .join("artifacts")
            .join(artifact.path.as_str()),
        b"changed",
    )
    .unwrap();
    assert!(
        runtime
            .load_image_attachments(&[message], &[])
            .await
            .is_err()
    );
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
fn artifact_write_is_idempotent_for_same_bytes_and_rejects_different_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("transcript.json");
    write_artifact(&path, b"first").unwrap();
    write_artifact(&path, b"first").unwrap();

    let error = write_artifact(&path, b"second").unwrap_err();

    assert!(matches!(error, RuntimeError::ArtifactWrite));
    assert_eq!(fs::read(path).unwrap(), b"first");
}
