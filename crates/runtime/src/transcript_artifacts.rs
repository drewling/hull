//! Durable transcript artifact writing and verified transcript history loading.

use crate::{Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, AttemptId, CommandId, ContentBlock, ContentHash, Message, OwnerFence, ProjectId,
    ProjectRelativePath, Role, RunId, ToolOutcome, TranscriptRecord,
};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};

struct TranscriptWriteRequest {
    project: ProjectId,
    run: RunId,
    attempt: AttemptId,
    sequence: u64,
    message: Message,
    fence: OwnerFence,
    require_current_owner: bool,
}

pub(super) struct ManualCompactionSummaryWriteRequest {
    pub(super) project: ProjectId,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) sequence: u64,
    pub(super) message: Message,
    pub(super) current_owner: OwnerFence,
    pub(super) source_owner: OwnerFence,
    pub(super) expected_source: hull_store::ContextTranscriptSnapshot,
}

impl Runtime {
    pub(super) async fn load_completed_chat_history(
        &self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
        current_task: hull_core::TaskId,
    ) -> Result<Vec<Message>, RuntimeError> {
        let sources = self
            .store_call(move |store| {
                store.completed_chat_history_sources(project, seat, current_task)
            })
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            let mut history = Vec::new();
            for source in sources {
                let input = crate::workflows::read_work_execution_input(
                    &artifact_root,
                    project,
                    source.input(),
                )?;
                history.extend(input.messages);
                for transcript in source.transcripts() {
                    history.push(read_transcript(
                        &artifact_root.join(transcript.artifact.path.as_str()),
                        &transcript.artifact.content_hash,
                    )?);
                }
            }
            let hook_call_ids = crate::hook_runtime::hook_audit_call_ids(&history);
            Ok(unique_messages_by_id(
                history
                    .into_iter()
                    .filter(|message| {
                        message.role() != hull_core::Role::System
                            || message.covered_up_to().is_some()
                            || crate::hook_runtime::is_hook_audit_message(message, &hook_call_ids)
                    })
                    .filter(|message| !crate::prompt_context::is_instruction_warning(message))
                    .collect(),
            ))
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn persist_transcript(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        sequence: u64,
        message: Message,
        fence: OwnerFence,
        _operation: ProjectId,
    ) -> Result<ArtifactRef, RuntimeError> {
        self.persist_transcript_with_owner_check(TranscriptWriteRequest {
            project,
            run,
            attempt,
            sequence,
            message,
            fence,
            require_current_owner: false,
        })
        .await
    }

    pub(super) async fn persist_compaction_summary(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        sequence: u64,
        message: Message,
        fence: OwnerFence,
    ) -> Result<ArtifactRef, RuntimeError> {
        self.persist_transcript_with_owner_check(TranscriptWriteRequest {
            project,
            run,
            attempt,
            sequence,
            message,
            fence,
            require_current_owner: true,
        })
        .await
    }

    pub(super) async fn persist_manual_compaction_summary(
        &self,
        request: ManualCompactionSummaryWriteRequest,
    ) -> Result<ArtifactRef, RuntimeError> {
        let ManualCompactionSummaryWriteRequest {
            project,
            run,
            attempt,
            sequence,
            message,
            current_owner,
            source_owner,
            expected_source,
        } = request;
        let bytes = serde_json::to_vec(&message).map_err(artifact_write_cause)?;
        let path = ProjectRelativePath::new(format!(
            "{project}/transcripts/{run}-{attempt}-{sequence}.json"
        ))
        .map_err(artifact_write_cause)?;
        let full_path = self.inner.artifact_root.join(path.as_str());
        let artifact = ArtifactRef {
            path,
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".to_owned()),
        };
        tokio::task::spawn_blocking(move || write_artifact(&full_path, &bytes))
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)??;
        self.store_call(move |store| {
            store.commit_manual_compaction_summary(
                hull_store::CommitManualCompactionSummaryInput {
                    command_id: CommandId::new(),
                    run,
                    attempt,
                    artifact: artifact.clone(),
                    sequence,
                    current_owner,
                    source_owner,
                    expected_source,
                },
            )?;
            Ok(artifact)
        })
        .await
    }

    async fn persist_transcript_with_owner_check(
        &self,
        request: TranscriptWriteRequest,
    ) -> Result<ArtifactRef, RuntimeError> {
        let TranscriptWriteRequest {
            project,
            run,
            attempt,
            sequence,
            message,
            fence,
            require_current_owner,
        } = request;
        let artifact = self
            .write_transcript_artifact(project, run, attempt, sequence, &message)
            .await?;
        self.store_call(move |store| {
            if require_current_owner {
                store.commit_transcript_for_current_owner(
                    CommandId::new(),
                    run,
                    artifact.clone(),
                    sequence,
                    fence,
                )?;
            } else {
                store.commit_transcript(
                    CommandId::new(),
                    run,
                    artifact.clone(),
                    sequence,
                    fence,
                )?;
            }
            Ok(artifact)
        })
        .await
    }

    pub(super) async fn write_transcript_artifact(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        sequence: u64,
        message: &Message,
    ) -> Result<ArtifactRef, RuntimeError> {
        let bytes = serde_json::to_vec(message).map_err(artifact_write_cause)?;
        let path = ProjectRelativePath::new(format!(
            "{project}/transcripts/{run}-{attempt}-{sequence}.json"
        ))
        .map_err(artifact_write_cause)?;
        let full_path = self.inner.artifact_root.join(path.as_str());
        let hash = ContentHash::sha256(&bytes);
        tokio::task::spawn_blocking(move || write_artifact(&full_path, &bytes))
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)??;
        Ok(ArtifactRef {
            path,
            content_hash: hash,
            media_type: Some("application/json".to_owned()),
        })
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

    pub(super) async fn load_transcript_records(
        &self,
        records: Vec<TranscriptRecord>,
    ) -> Result<Vec<Message>, RuntimeError> {
        let artifact_root = self.inner.artifact_root.clone();
        tokio::task::spawn_blocking(move || {
            records
                .into_iter()
                .map(|record| {
                    read_transcript(
                        &artifact_root.join(record.artifact.path.as_str()),
                        &record.artifact.content_hash,
                    )
                })
                .collect()
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)?
    }
}

pub(super) fn unique_messages_by_id(messages: Vec<Message>) -> Vec<Message> {
    let mut seen = HashSet::new();
    messages
        .into_iter()
        .filter(|message| seen.insert(message.id()))
        .collect()
}

pub(super) fn image_artifacts(messages: &[Message]) -> Vec<ArtifactRef> {
    fn collect(blocks: &[ContentBlock], artifacts: &mut Vec<ArtifactRef>) {
        for block in blocks {
            let artifact = match block {
                ContentBlock::Image { artifact } => Some(artifact),
                ContentBlock::ToolResult(result) => {
                    if let ToolOutcome::Success { content } = result.outcome() {
                        collect(content, artifacts);
                    }
                    None
                }
                ContentBlock::Text { .. } | ContentBlock::ToolCall(_) => None,
            };
            if let Some(artifact) = artifact
                && !artifacts.iter().any(|existing| {
                    existing.path == artifact.path && existing.content_hash == artifact.content_hash
                })
            {
                artifacts.push(artifact.clone());
            }
        }
    }

    let mut artifacts = Vec::new();
    for message in messages {
        if matches!(message.role(), Role::User | Role::Tool) {
            collect(message.content(), &mut artifacts);
        }
    }
    artifacts
}

fn artifact_write_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    RuntimeError::ArtifactWriteCause(Box::new(error))
}

fn transcript_read_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    RuntimeError::TranscriptReadCause(Box::new(error))
}

pub(super) fn read_transcript(
    path: &Path,
    expected_hash: &ContentHash,
) -> Result<Message, RuntimeError> {
    let bytes = fs::read(path).map_err(transcript_read_cause)?;
    if &ContentHash::sha256(&bytes) != expected_hash {
        return Err(RuntimeError::TranscriptRead);
    }
    serde_json::from_slice(&bytes).map_err(transcript_read_cause)
}

/// Publish an immutable private artifact below an artifact root without resolving any
/// user-replaceable path component after it has been opened.
#[cfg(test)]
pub(crate) fn write_private_artifact_beneath(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    write_private_artifact_beneath_with_hooks(
        artifact_root,
        relative_path,
        bytes,
        || {},
        || {},
        || {},
    )
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PrivateArtifactIdentity {
    root_device: u64,
    root_inode: u64,
    parent_device: u64,
    parent_inode: u64,
    file_device: u64,
    file_inode: u64,
}

#[cfg(test)]
pub(crate) enum CheckpointArtifactReadError {
    Unsafe,
    Unavailable(RuntimeError),
}

#[cfg(test)]
pub(crate) fn read_checkpoint_artifact_beneath(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
) -> Result<Option<Vec<u8>>, CheckpointArtifactReadError> {
    #[cfg(unix)]
    {
        checkpoint_artifact::read_beneath_classified(artifact_root, relative_path)
    }
    #[cfg(not(unix))]
    {
        let _ = (artifact_root, relative_path);
        Err(CheckpointArtifactReadError::Unavailable(
            RuntimeError::ContextCheckpointUnavailable,
        ))
    }
}

#[cfg(test)]
fn read_private_artifact_beneath_with(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    after_open: impl FnOnce(),
) -> Result<Option<Vec<u8>>, RuntimeError> {
    #[cfg(unix)]
    {
        checkpoint_artifact::read_beneath_with(artifact_root, relative_path, after_open)
    }
    #[cfg(not(unix))]
    {
        let _ = (artifact_root, relative_path, after_open);
        Err(RuntimeError::ContextCheckpointUnavailable)
    }
}

#[cfg(test)]
fn write_private_artifact_beneath_with(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
    after_parent_open: impl FnOnce(),
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    write_private_artifact_beneath_with_hooks(
        artifact_root,
        relative_path,
        bytes,
        after_parent_open,
        || {},
        || {},
    )
}

#[cfg(test)]
fn write_private_artifact_beneath_after_publish(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
    after_publish: impl FnOnce(),
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    write_private_artifact_beneath_with_hooks(
        artifact_root,
        relative_path,
        bytes,
        || {},
        || {},
        after_publish,
    )
}
#[cfg(test)]
fn write_private_artifact_beneath_before_publish(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
    before_publish: impl FnOnce(),
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    write_private_artifact_beneath_with_hooks(
        artifact_root,
        relative_path,
        bytes,
        || {},
        before_publish,
        || {},
    )
}

#[cfg(test)]
fn write_private_artifact_beneath_with_hooks(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
    after_parent_open: impl FnOnce(),
    before_publish: impl FnOnce(),
    after_publish: impl FnOnce(),
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    #[cfg(unix)]
    {
        checkpoint_artifact::write_beneath(
            artifact_root,
            relative_path,
            bytes,
            after_parent_open,
            before_publish,
            after_publish,
        )
    }
    #[cfg(not(unix))]
    {
        let _ = (
            artifact_root,
            relative_path,
            bytes,
            after_parent_open,
            before_publish,
            after_publish,
        );
        Err(RuntimeError::ArtifactWrite)
    }
}

#[cfg(all(unix, test))]
mod checkpoint_artifact;

pub(crate) fn write_artifact(final_path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    let parent = final_path.parent().ok_or(RuntimeError::ArtifactWrite)?;
    fs::create_dir_all(parent).map_err(artifact_write_cause)?;
    if final_path.exists() {
        let metadata = fs::symlink_metadata(final_path).map_err(artifact_write_cause)?;
        if !metadata.file_type().is_file() {
            return Err(RuntimeError::ArtifactWrite);
        }
        let existing = fs::read(final_path).map_err(artifact_write_cause)?;
        if ContentHash::sha256(&existing) == ContentHash::sha256(bytes) {
            return Ok(());
        }
        return Err(RuntimeError::ArtifactWrite);
    }
    let temporary = parent.join(format!(".{}.tmp", RunId::new()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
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
mod tests;
