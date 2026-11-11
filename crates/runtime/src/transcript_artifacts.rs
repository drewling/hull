//! Durable transcript artifact writing and verified transcript history loading.

use crate::{Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, ProjectId, ProjectRelativePath, Role, RunId,
    ToolOutcome,
};
use hull_store::ChatHistory;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};

impl Runtime {
    pub(super) async fn load_completed_chat_history(
        &self,
        project: ProjectId,
        seat: hull_core::SeatId,
        current_task: Option<hull_core::TaskId>,
    ) -> Result<Vec<Message>, RuntimeError> {
        let entries = self
            .store_call(move |store| store.completed_chat_history(project, seat, current_task))
            .await?;
        self.chat_history_messages(Some(project), entries).await
    }

    /// The Hull lead's earlier completed turns, which form one continuous conversation.
    pub(super) async fn load_host_chat_history(&self) -> Result<Vec<Message>, RuntimeError> {
        let entries = self.store_call(|store| store.host_chat_history()).await?;
        self.chat_history_messages(None, entries).await
    }

    pub(super) async fn chat_history_messages(
        &self,
        project: Option<ProjectId>,
        entries: Vec<ChatHistory>,
    ) -> Result<Vec<Message>, RuntimeError> {
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            let mut history = Vec::new();
            for (input, transcripts) in entries {
                if let (Some(input), Some(project)) = (input, project) {
                    history.extend(
                        crate::workflows::read_work_execution_input(
                            &artifact_root,
                            project,
                            &input,
                        )?
                        .messages,
                    );
                }
                history.extend(transcripts.into_iter().map(|transcript| transcript.message));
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

    pub(super) async fn persist_transcript(
        &self,
        run: RunId,
        attempt: hull_core::AttemptId,
        message: Message,
    ) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.append_transcript(run, attempt, message))
            .await
    }

    pub async fn write_work_evidence_artifact(
        &self,
        project: ProjectId,
        run: RunId,
        message: &Message,
    ) -> Result<ArtifactRef, RuntimeError> {
        let bytes = serde_json::to_vec(message).map_err(artifact_write_cause)?;
        let path = ProjectRelativePath::new(format!(
            "{project}/work-evidence/{run}-{}.json",
            message.id()
        ))
        .map_err(artifact_write_cause)?;
        let full_path = self.inner.artifact_root.join(path.as_str());
        let content_hash = ContentHash::sha256(&bytes);
        tokio::task::spawn_blocking(move || write_artifact(&full_path, &bytes))
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)??;
        Ok(ArtifactRef {
            path,
            content_hash,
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
    ) -> Result<(Vec<Message>, u64), RuntimeError> {
        let records = self
            .store_call(move |store| store.transcripts_for_run(run))
            .await?;
        let high_water = records.last().map_or(0, |record| record.sequence);
        Ok((
            records.into_iter().map(|record| record.message).collect(),
            high_water,
        ))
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
    if result.is_err()
        && let Err(error) = fs::remove_file(temporary)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(kind = ?error.kind(), "could not remove temporary transcript artifact");
    }
    result
}

#[cfg(test)]
mod tests;
