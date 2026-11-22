use super::{image_artifacts, write_artifact};
use crate::RuntimeError;
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, Role,
    ToolCallId, ToolOutcome, ToolResult,
};
use std::{error::Error, fs};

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
