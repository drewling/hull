//! Durable transcript artifact writing and verified transcript history loading.

use crate::{Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, DomainEvent, EventCursor, Message, ProjectId,
    ProjectRelativePath, Role, RunId, ToolOutcome, TranscriptRecord,
};
use hull_store::ChatHistorySource;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};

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
        self.filter_cleared_context_history(project, seat, sources, Vec::new())
            .await
    }

    pub(super) async fn filter_cleared_context_history(
        &self,
        project: ProjectId,
        seat: hull_core::SeatId,
        sources: Vec<ChatHistorySource>,
        fallback_transcripts: Vec<TranscriptRecord>,
    ) -> Result<Vec<Message>, RuntimeError> {
        let (runs, boundary) = self
            .store_call(move |store| {
                let runs = store
                    .seat_transcript_run_sources(project, seat)?
                    .into_iter()
                    .map(|source| source.run)
                    .collect::<Vec<_>>();
                let mut cursor = EventCursor::ZERO;
                let mut boundary = None;
                loop {
                    let page = store.events_after(project, cursor, 10_000)?;
                    let full_page = page.events.len() == 10_000;
                    cursor = page.next_cursor;
                    boundary = page
                        .events
                        .into_iter()
                        .rev()
                        .find_map(|envelope| match envelope.event {
                            DomainEvent::TranscriptContextCleared {
                                seat: event_seat,
                                run,
                                sequence,
                            } if event_seat == seat => Some((run, sequence)),
                            _ => None,
                        })
                        .or(boundary);
                    if !full_page {
                        break;
                    }
                }
                Ok((runs, boundary))
            })
            .await?;
        let boundary = boundary
            .map(|boundary| {
                runs.iter()
                    .position(|run| *run == boundary.0)
                    .map(|index| (boundary, index))
                    .ok_or(hull_store::StoreError::MalformedRecord)
            })
            .transpose()?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            let is_after_boundary = |run_index: usize, sequence: Option<u64>| {
                boundary.is_none_or(|((_, boundary_sequence), boundary_index)| {
                    run_index > boundary_index
                        || sequence.is_some_and(|sequence| {
                            run_index == boundary_index && sequence > boundary_sequence
                        })
                })
            };
            let mut history = Vec::new();
            for source in sources {
                let input_run_index = runs
                    .iter()
                    .position(|run| *run == source.input_run())
                    .ok_or(hull_store::StoreError::MalformedRecord)?;
                if is_after_boundary(input_run_index, None) {
                    let input = crate::workflows::read_work_execution_input(
                        &artifact_root,
                        project,
                        source.input(),
                    )?;
                    history.extend(input.messages);
                }
                for transcript in source.transcripts() {
                    let transcript_run_index = runs
                        .iter()
                        .position(|run| *run == transcript.run)
                        .ok_or(hull_store::StoreError::MalformedRecord)?;
                    if is_after_boundary(transcript_run_index, Some(transcript.sequence)) {
                        history.push(transcript.message.clone());
                    }
                }
            }
            for transcript in fallback_transcripts {
                let transcript_run_index = runs
                    .iter()
                    .position(|run| *run == transcript.run)
                    .ok_or(hull_store::StoreError::MalformedRecord)?;
                if is_after_boundary(transcript_run_index, Some(transcript.sequence)) {
                    history.push(transcript.message);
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

    pub(super) async fn persist_transcript(
        &self,
        run: RunId,
        attempt: hull_core::AttemptId,
        message: Message,
    ) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.append_transcript(run, attempt, message))
            .await
    }

    pub(super) async fn write_work_evidence_artifact(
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

    pub(super) fn load_transcript_records(records: Vec<TranscriptRecord>) -> Vec<Message> {
        records.into_iter().map(|record| record.message).collect()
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
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests;
