//! Durable transcript artifact writing and verified transcript history loading.

use crate::{Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, AttemptId, CommandId, ContentHash, Message, OwnerFence, ProjectId,
    ProjectRelativePath, RunId,
};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};

impl Runtime {
    pub(super) async fn persist_transcript(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        sequence: u64,
        message: Message,
        fence: OwnerFence,
    ) -> Result<ArtifactRef, RuntimeError> {
        let bytes = serde_json::to_vec(&message).map_err(artifact_write_cause)?;
        let path = ProjectRelativePath::new(format!(
            "{project}/transcripts/{run}-{attempt}-{sequence}.json"
        ))
        .map_err(artifact_write_cause)?;
        let full_path = self.inner.artifact_root.join(path.as_str());
        let hash = ContentHash::sha256(&bytes);
        tokio::task::spawn_blocking(move || write_artifact(&full_path, &bytes))
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)??;
        let artifact = ArtifactRef {
            path,
            content_hash: hash,
            media_type: Some("application/json".to_owned()),
        };
        self.store_call(move |store| {
            store.commit_transcript(CommandId::new(), run, artifact.clone(), sequence, fence)?;
            Ok(artifact)
        })
        .await
    }

    #[cfg(test)]
    pub(super) async fn load_transcript_history(
        &self,
        run: RunId,
    ) -> Result<Vec<Message>, RuntimeError> {
        self.load_transcript_history_with_snapshot(run)
            .await
            .map(|(history, _)| history)
    }

    pub(super) async fn load_transcript_history_with_snapshot(
        &self,
        run: RunId,
    ) -> Result<(Vec<Message>, hull_store::ContextTranscriptSnapshot), RuntimeError> {
        let (transcripts, snapshot) = self
            .store_call(move |store| store.context_transcripts_with_snapshot(run))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        let history = tokio::task::spawn_blocking(move || {
            transcripts
                .into_iter()
                .map(|transcript| {
                    read_transcript(
                        &artifact_root.join(transcript.artifact.path.as_str()),
                        &transcript.artifact.content_hash,
                    )
                })
                .collect::<Result<Vec<_>, RuntimeError>>()
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)??;
        Ok((history, snapshot))
    }
}

fn artifact_write_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    RuntimeError::ArtifactWriteCause(Box::new(error))
}

fn transcript_read_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    RuntimeError::TranscriptReadCause(Box::new(error))
}

fn read_transcript(path: &Path, expected_hash: &ContentHash) -> Result<Message, RuntimeError> {
    let bytes = fs::read(path).map_err(transcript_read_cause)?;
    if &ContentHash::sha256(&bytes) != expected_hash {
        return Err(RuntimeError::TranscriptRead);
    }
    serde_json::from_slice(&bytes).map_err(transcript_read_cause)
}

pub(crate) fn write_artifact(final_path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    write_artifact_with_mode(final_path, bytes, None)
}

pub(crate) fn write_private_artifact(final_path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    write_artifact_with_mode(final_path, bytes, Some(0o600))
}

fn write_artifact_with_mode(
    final_path: &Path,
    bytes: &[u8],
    unix_mode: Option<u32>,
) -> Result<(), RuntimeError> {
    let parent = final_path.parent().ok_or(RuntimeError::ArtifactWrite)?;
    fs::create_dir_all(parent).map_err(artifact_write_cause)?;
    if final_path.exists() {
        let metadata = fs::symlink_metadata(final_path).map_err(artifact_write_cause)?;
        if !metadata.file_type().is_file() {
            return Err(RuntimeError::ArtifactWrite);
        }
        let existing = fs::read(final_path).map_err(artifact_write_cause)?;
        if ContentHash::sha256(&existing) == ContentHash::sha256(bytes) {
            #[cfg(unix)]
            if let Some(mode) = unix_mode {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(final_path, fs::Permissions::from_mode(mode))
                    .map_err(artifact_write_cause)?;
            }
            return Ok(());
        }
        return Err(RuntimeError::ArtifactWrite);
    }
    let temporary = parent.join(format!(".{}.tmp", RunId::new()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        if let Some(mode) = unix_mode {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = unix_mode;
        let mut file = options.open(&temporary).map_err(artifact_write_cause)?;
        file.write_all(bytes).map_err(artifact_write_cause)?;
        file.sync_all().map_err(artifact_write_cause)?;
        drop(file);
        fs::rename(&temporary, final_path).map_err(artifact_write_cause)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(artifact_write_cause)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{read_transcript, write_artifact, write_private_artifact};
    use crate::RuntimeError;
    use hull_core::{ContentHash, Message};
    use std::{error::Error, fs};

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
        let path = directory.path().join("continuity/checkpoint.json");

        write_private_artifact(&path, b"private checkpoint").unwrap();

        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
