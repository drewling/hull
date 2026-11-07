use super::{
    image_artifacts, read_private_artifact_beneath_with, read_transcript, write_artifact,
    write_private_artifact_beneath_after_publish, write_private_artifact_beneath_before_publish,
    write_private_artifact_beneath_with,
};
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
            None,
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
fn transcript_parse_failure_retains_source_and_public_message() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("transcript.json");
    fs::write(&path, b"not json").unwrap();

    let error = read_transcript(&path, &ContentHash::sha256(b"not json")).unwrap_err();

    assert_eq!(
        error.to_string(),
        "committed transcript history could not be read or verified"
    );
    assert!(
        Error::source(&error)
            .and_then(|source| source.downcast_ref::<serde_json::Error>())
            .is_some()
    );
}

#[test]
fn transcript_hash_mismatch_keeps_the_existing_public_error() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("transcript.json");
    let bytes = serde_json::to_vec(&Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "hello".to_owned(),
        }],
    ))
    .unwrap();
    fs::write(&path, &bytes).unwrap();

    let error = read_transcript(&path, &ContentHash::sha256(b"other")).unwrap_err();

    assert!(matches!(error, RuntimeError::TranscriptRead));
    assert_eq!(
        error.to_string(),
        "committed transcript history could not be read or verified"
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

#[cfg(unix)]
#[test]
fn private_artifact_is_not_accessible_to_group_or_other_users() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let relative = ProjectRelativePath::new("continuity/checkpoint.json")
        .expect("valid private artifact path");
    super::write_private_artifact_beneath(directory.path(), &relative, b"private checkpoint")
        .unwrap();

    assert_eq!(
        fs::metadata(directory.path().join("continuity/checkpoint.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[cfg(unix)]
#[test]
fn checkpoint_publication_stays_in_open_directory_after_symlink_swap() {
    use std::os::unix::fs::symlink;

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let outside = tempfile::tempdir().expect("outside directory");
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    let relative =
        ProjectRelativePath::new(format!("seats/{project}/{seat}/continuity/checkpoint.json"))
            .expect("valid checkpoint path");
    let continuity = artifact_root
        .path()
        .join(format!("seats/{project}/{seat}/continuity"));
    let moved = continuity.with_file_name("continuity-opened");

    let result = write_private_artifact_beneath_after_publish(
        artifact_root.path(),
        &relative,
        b"sensitive summary",
        || {
            fs::rename(&continuity, &moved).expect("move opened directory within root");
            symlink(outside.path(), &continuity).expect("replace path with outside symlink");
        },
    );

    assert!(matches!(result, Err(RuntimeError::ArtifactWriteCause(_))));
    assert_eq!(fs::read_dir(moved).unwrap().count(), 1);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn checkpoint_publication_rejects_parent_moved_outside_root_before_writing() {
    use std::os::unix::fs::symlink;

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let outside = tempfile::tempdir().expect("outside directory");
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    let relative =
        ProjectRelativePath::new(format!("seats/{project}/{seat}/continuity/checkpoint.json"))
            .expect("valid checkpoint path");
    let continuity = artifact_root
        .path()
        .join(format!("seats/{project}/{seat}/continuity"));
    let moved = outside.path().join("moved-continuity");

    let result = write_private_artifact_beneath_with(
        artifact_root.path(),
        &relative,
        b"private summary",
        || {
            fs::rename(&continuity, &moved).expect("move opened directory outside root");
            symlink(outside.path(), &continuity).expect("replace path with symlink");
        },
    );

    assert!(result.is_err());
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn checkpoint_publication_never_replaces_a_competing_hash_path() {
    use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    let relative =
        ProjectRelativePath::new(format!("seats/{project}/{seat}/continuity/checkpoint.json"))
            .expect("valid checkpoint path");
    let destination = artifact_root.path().join(relative.as_str());

    let result = write_private_artifact_beneath_before_publish(
        artifact_root.path(),
        &relative,
        b"candidate bytes",
        || {
            let mut competing = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&destination)
                .expect("competing publisher creates hash path");
            competing.write_all(b"different bytes").unwrap();
        },
    );

    assert!(matches!(result, Err(RuntimeError::ArtifactWrite)));
    assert_eq!(fs::read(destination).unwrap(), b"different bytes");
}

#[cfg(unix)]
#[test]
fn checkpoint_read_rejects_path_swapped_after_open() {
    use std::os::unix::fs::symlink;

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let outside = tempfile::tempdir().expect("outside directory");
    let relative = ProjectRelativePath::new("seats/project/seat/continuity/checkpoint.json")
        .expect("current checkpoint path");
    super::write_private_artifact_beneath(artifact_root.path(), &relative, b"checkpoint")
        .expect("write private checkpoint");
    let continuity = artifact_root.path().join("seats/project/seat/continuity");
    let moved = continuity.with_file_name("continuity-opened");

    let result = read_private_artifact_beneath_with(artifact_root.path(), &relative, || {
        fs::rename(&continuity, &moved).expect("move opened checkpoint directory");
        symlink(outside.path(), &continuity).expect("replace checkpoint path with symlink");
    });

    assert!(result.is_err());
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}
