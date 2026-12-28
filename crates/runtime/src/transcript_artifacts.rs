//! Durable transcript artifact writing and verified transcript history loading.

use crate::{Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath,
    Role, RunId, ToolOutcome, image_media_type,
};
use hull_store::ChatHistory;
#[cfg(not(windows))]
use std::fs::File;
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::Arc,
};

/// Most an image may hold. Each provider gets a copy resized to its own limits.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Most any other attached file may hold. Providers receive it unchanged.
pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// Attached files at or below this size go directly into a provider request; larger ones stay
/// local for the model to read.
pub(crate) const MAX_INLINE_FILE_BYTES: usize = 64 * 1024;

/// Added, for the model only, to what the user asked a turn they stopped.
const STOPPED_REQUEST: &str = "[Hull: the user stopped the turn that was answering this. The request, and anything it said about how to reply, ended there. Do not apply it to later messages unless the user asks for it again.]";

pub(crate) type LoadedAttachment = (ArtifactRef, Arc<[u8]>);

impl Runtime {
    /// Stores a PNG, JPEG or WebP attachment for a user message. The bytes are borrowed from the caller's
    /// owner, so a shared buffer is written without a copy.
    ///
    /// # Errors
    /// Returns an error if the image is invalid, exceeds `MAX_IMAGE_BYTES`, or cannot be stored.
    pub async fn write_image_attachment(
        &self,
        bytes: impl AsRef<[u8]> + Send + 'static,
        media_type: String,
    ) -> Result<ArtifactRef, RuntimeError> {
        let valid = image_media_type(bytes.as_ref()) == Some(media_type.as_str());
        if !valid || bytes.as_ref().len() > MAX_IMAGE_BYTES {
            return Err(RuntimeError::ArtifactWrite);
        }
        let mut artifact = self.store_attachment(bytes).await?;
        artifact.media_type = Some(media_type);
        Ok(artifact)
    }

    /// Stores a user-selected file as an opaque attachment. Larger files remain local and the
    /// message projects their immutable path for `project.read_file`.
    ///
    /// # Errors
    /// Returns an error if the file exceeds `MAX_FILE_BYTES` or cannot be stored.
    pub async fn write_file_attachment(
        &self,
        bytes: impl AsRef<[u8]> + Send + 'static,
    ) -> Result<ArtifactRef, RuntimeError> {
        if bytes.as_ref().len() > MAX_FILE_BYTES {
            return Err(RuntimeError::FileTooLarge);
        }
        let local = bytes.as_ref().len() > MAX_INLINE_FILE_BYTES;
        let mut artifact = self.store_attachment(bytes).await?;
        if local {
            artifact.media_type = Some(ArtifactRef::LOCAL_FILE_MEDIA_TYPE.into());
        }
        Ok(artifact)
    }

    pub(super) fn attachment_path(&self, artifact: &ArtifactRef) -> std::path::PathBuf {
        self.inner.artifact_root.join(artifact.path.as_str())
    }

    pub async fn load_attachment_bytes(
        &self,
        artifact: ArtifactRef,
    ) -> Result<Arc<[u8]>, RuntimeError> {
        let root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            read_attachment(&root, &artifact).ok_or(RuntimeError::AttachmentUnavailable)
        })
        .await
    }

    async fn store_attachment(
        &self,
        bytes: impl AsRef<[u8]> + Send + 'static,
    ) -> Result<ArtifactRef, RuntimeError> {
        let path = ProjectRelativePath::new(format!("attachments/{}", uuid::Uuid::now_v7()))
            .map_err(artifact_write_cause)?;
        let content_hash = ContentHash::sha256(bytes.as_ref());
        let full_path = self.inner.artifact_root.join(path.as_str());
        self.blocking_call(move || write_artifact(&full_path, bytes.as_ref()))
            .await?;
        Ok(ArtifactRef {
            path,
            content_hash,
            media_type: Some("application/octet-stream".into()),
        })
    }

    /// Reads back the files and images the messages cite, validating each against its hash.
    ///
    /// # Errors
    /// Returns an error if an attachment is missing, changed or cannot be read.
    pub async fn load_image_attachments(
        &self,
        messages: &[Message],
    ) -> Result<Vec<LoadedAttachment>, RuntimeError> {
        let artifacts = cited_attachments(messages);
        let root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            artifacts
                .into_iter()
                .map(|artifact| {
                    let bytes = read_attachment(&root, &artifact)
                        .ok_or(RuntimeError::AttachmentUnavailable)?;
                    Ok((artifact, bytes))
                })
                .collect()
        })
        .await
    }

    /// Only finished turns can continue without their files. New input is checked strictly. Each
    /// file is checked and dropped, so a long chat's images are not all held at once.
    pub(super) async fn leave_out_missing_attachments(
        &self,
        history: &mut [Message],
    ) -> Result<(), RuntimeError> {
        let artifacts = cited_attachments(history);
        let root = self.inner.artifact_root.clone();
        let missing: Vec<ArtifactRef> = self
            .blocking_call(move || {
                Ok(artifacts
                    .into_iter()
                    .filter(|artifact| read_attachment(&root, artifact).is_none())
                    .collect())
            })
            .await?;
        if !missing.is_empty() {
            for message in history
                .iter_mut()
                .filter(|m| matches!(m.role(), Role::User | Role::Tool))
            {
                message.project_attachments(|block| match block {
                    ContentBlock::Image { artifact } | ContentBlock::File { artifact, .. }
                        if missing.contains(artifact) =>
                    {
                        Some("[Earlier attachment unavailable. Ask for it again if needed.]".into())
                    }
                    _ => None,
                });
            }
        }
        Ok(())
    }

    pub(super) async fn load_completed_chat_history(
        &self,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
    ) -> Result<Vec<Message>, RuntimeError> {
        let entries = self
            .store_call(move |store| match project {
                Some(project) => store.completed_chat_history(project, seat),
                None => store.host_chat_history(),
            })
            .await?;
        Ok(Self::chat_history_messages(entries))
    }

    /// Loads the prior chat for a generation: a project seat's, or the Hull lead's when `project`
    /// is `None`. It starts at the newest valid summary's coverage target, across run boundaries.
    ///
    /// If no summary qualifies, or the marker is missing or changed after prompt filtering, the
    /// full history is used rather than silently dropping uncovered messages.
    pub(super) async fn load_generation_chat_history(
        &self,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
    ) -> Result<Vec<Message>, RuntimeError> {
        let candidate = self
            .store_call(move |store| store.chat_history_from_summary(project, seat))
            .await?;
        if let Some((summary_id, covered_up_to, history)) = candidate {
            let mut history = Self::chat_history_messages(history);
            if summary_projection_resolves(&history, summary_id, covered_up_to) {
                let projected = crate::context_compaction::covered_summary_projection(&history);
                if projected.iter().any(|message| message.id() == summary_id) {
                    history = projected.into_owned();
                    history
                        .iter_mut()
                        .for_each(Message::clear_provider_reasoning);
                    return Ok(history);
                }
            }
        }
        let mut history = self.load_completed_chat_history(project, seat).await?;
        history
            .iter_mut()
            .for_each(Message::clear_provider_reasoning);
        Ok(history)
    }

    pub(super) fn chat_history_messages(entries: Vec<ChatHistory>) -> Vec<Message> {
        let mut history = Vec::new();
        for (input, transcripts, stopped) in entries {
            let messages = input
                .into_iter()
                .flatten()
                .chain(transcripts.into_iter().map(|transcript| transcript.message));
            history.extend(messages.map(|message| {
                // A teammate's work and Hull's own notes carry a sender; a summary covers others.
                let asked_by_user = message.role() == Role::User
                    && message.sender_label().is_none()
                    && message.covered_up_to().is_none();
                if stopped && asked_by_user {
                    message.with_added_text(STOPPED_REQUEST)
                } else {
                    message
                }
            }));
        }
        let history = unique_messages_by_id(
            history
                .into_iter()
                .filter(|message| {
                    message.role() != hull_core::Role::System || message.covered_up_to().is_some()
                })
                .collect(),
        );
        answer_unfinished_tool_calls(history)
    }

    /// The folders and working directory a new message's relative links resolve against: the
    /// seat's folders in a project, the user's home in Hull chat. None when they cannot be read.
    pub(crate) async fn message_path_context(
        &self,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
    ) -> Option<hull_core::MessagePathContext> {
        let Some(project) = project else {
            let home = self.inner.shell_environment.current()?.user_root.clone()?;
            return Some(hull_core::MessagePathContext {
                folders: hull_core::ProjectFolders::new(home.clone(), Vec::new()),
                working_directory: home,
            });
        };
        match self.resolved_seat_working_directory(project, seat).await {
            Ok((folders, working_directory)) => Some(hull_core::MessagePathContext {
                folders,
                working_directory,
            }),
            Err(error) => {
                tracing::warn!(%project, %seat, %error, "message path context unavailable");
                None
            }
        }
    }

    pub(super) async fn persist_transcript(
        &self,
        run: RunId,
        attempt: hull_core::AttemptId,
        message: Message,
    ) -> Result<(), RuntimeError> {
        // Links in what a seat or its user wrote resolve against the folders in effect now.
        let message = if matches!(message.role(), Role::Assistant | Role::User)
            && message.path_context().is_none()
        {
            let context = self
                .store_call(move |store| store.transcript_run_context(run))
                .await?;
            match self
                .message_path_context(context.project(), context.owner)
                .await
            {
                Some(path_context) => message.with_path_context(path_context),
                None => message,
            }
        } else {
            message
        };
        let changes = self.inner.changes.clone();
        let active = self
            .inner
            .active
            .lock()
            .ok()
            .and_then(|runs| runs.get(&run).cloned());
        self.store_call(move |store| {
            let context = store.append_transcript(run, attempt, &message)?;
            if message.role() == Role::Assistant
                && let Some(active) = active
            {
                if let Ok(mut response) = active.live_response.lock() {
                    *response = None;
                }
                active.response_changed.send_modify(|saved| *saved += 1);
            }
            // Publish inside the tracked worker so a dropped waiter cannot lose the hint.
            drop(
                changes.send(crate::RuntimeChange::Transcript(crate::RunChange {
                    project: context.project(),
                    owner: context.owner,
                    run,
                    state: None,
                })),
            );
            Ok(())
        })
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
        self.blocking_call(move || write_artifact(&full_path, &bytes))
            .await?;
        Ok(ArtifactRef {
            path,
            content_hash,
            media_type: Some("application/json".to_owned()),
        })
    }
}

/// A run that failed, was stopped or was interrupted can leave tool calls with no result. Providers
/// reject such a call, so each gets a result saying its outcome is unknown, which tells the next
/// turn to check the world instead of assuming the call did or did not happen. Calls with results
/// keep them as confirmed effects. Nothing is replayed.
fn answer_unfinished_tool_calls(history: Vec<Message>) -> Vec<Message> {
    let answered = history
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.call_id()),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let mut repaired = Vec::with_capacity(history.len());
    // A message and its answer can be saved while a call runs; they go after its result.
    let mut open = HashSet::new();
    let mut held = Vec::new();
    for message in history {
        if message.role() == hull_core::Role::Tool {
            for block in message.content() {
                if let ContentBlock::ToolResult(result) = block {
                    open.remove(&result.call_id());
                }
            }
            repaired.push(message);
            if open.is_empty() {
                repaired.append(&mut held);
            }
            continue;
        }
        if !open.is_empty()
            && matches!(
                message.role(),
                hull_core::Role::User | hull_core::Role::Assistant
            )
        {
            held.push(message);
            continue;
        }
        let (unfinished_calls, running): (Vec<_>, Vec<_>) = message
            .content()
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolCall(call) => Some(call.id()),
                _ => None,
            })
            .partition(|call| !answered.contains(call));
        open.extend(running);
        let unfinished = unfinished_calls
            .iter()
            .map(|&call| {
                ContentBlock::ToolResult(hull_core::ToolResult::new(
                    call,
                    ToolOutcome::Error {
                        code: "outcome_unknown".to_owned(),
                        message: "The run ended before this call finished. It may or may not \
                                  have taken effect; check before relying on it or repeating it."
                            .to_owned(),
                    },
                ))
            })
            .collect::<Vec<_>>();
        repaired.push(message);
        if let Some(first) = unfinished_calls.first() {
            // Derived from the call so the same history yields the same message each load.
            let id = MessageId::from_uuid(first.as_uuid());
            repaired.push(Message::new(id, Role::Tool, unfinished));
        }
    }
    repaired.append(&mut held);
    repaired
}

fn summary_projection_resolves(
    history: &[Message],
    summary_id: MessageId,
    covered_up_to: MessageId,
) -> bool {
    let target_position = history
        .iter()
        .position(|message| message.id() == covered_up_to);
    let summary_position = history.iter().position(|message| {
        message.id() == summary_id && message.covered_up_to() == Some(covered_up_to)
    });
    matches!((target_position, summary_position), (Some(target), Some(summary)) if target < summary)
}

pub(super) fn unique_messages_by_id(messages: Vec<Message>) -> Vec<Message> {
    let mut seen = HashSet::new();
    messages
        .into_iter()
        .filter(|message| seen.insert(message.id()))
        .collect()
}

/// Every attachment a request for these messages loads, once each: their images, and the files
/// a user sent that are small enough to go inline.
pub(super) fn cited_attachments(messages: &[Message]) -> Vec<ArtifactRef> {
    let mut artifacts = image_artifacts(messages);
    for message in messages
        .iter()
        .filter(|message| message.role() == Role::User)
    {
        for block in message.content() {
            if let ContentBlock::File { artifact, .. } = block
                && !artifact.is_local_file()
                && !artifacts.contains(artifact)
            {
                artifacts.push(artifact.clone());
            }
        }
    }
    artifacts
}

pub(super) fn image_artifacts(messages: &[Message]) -> Vec<ArtifactRef> {
    let mut artifacts = Vec::new();
    for message in messages {
        push_image_artifacts(message, &mut artifacts);
    }
    artifacts
}

/// Adds the images a user or tool message cites that `artifacts` does not hold yet.
pub(super) fn push_image_artifacts(message: &Message, artifacts: &mut Vec<ArtifactRef>) {
    if matches!(message.role(), Role::User | Role::Tool) {
        for block in message.content() {
            block.visit_images(&mut |artifact| {
                if !artifacts.contains(artifact) {
                    artifacts.push(artifact.clone());
                }
            });
        }
    }
}

pub(super) fn read_attachment(root: &Path, artifact: &ArtifactRef) -> Option<Arc<[u8]>> {
    if !artifact.is_image()
        && !matches!(
            artifact.media_type.as_deref(),
            Some("application/octet-stream" | ArtifactRef::LOCAL_FILE_MEDIA_TYPE)
        )
    {
        return None;
    }
    let file = crate::workflows::open_artifact_file(root, artifact).ok()?;
    let mut bytes = Vec::new();
    file.take((MAX_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_IMAGE_BYTES || ContentHash::sha256(&bytes) != artifact.content_hash {
        return None;
    }
    Some(Arc::from(bytes))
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
        publish_staged_artifact(&temporary, final_path, parent).map_err(artifact_write_cause)?;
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

#[cfg(not(windows))]
fn publish_staged_artifact(
    temporary: &Path,
    destination: &Path,
    parent: &Path,
) -> std::io::Result<()> {
    fs::rename(temporary, destination)?;
    File::open(parent)?.sync_all()
}

#[cfg(windows)]
fn publish_staged_artifact(
    temporary: &Path,
    destination: &Path,
    parent: &Path,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

    // Win32 cannot sync a directory through File::open. Use write-through publication of the
    // already flushed file, with both names in the same directory and replacement disabled.
    let parent = fs::canonicalize(parent)?;
    let native_path = |path: &Path| -> std::io::Result<Vec<u16>> {
        let leaf = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(parent
            .join(leaf)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect())
    };
    let from = native_path(temporary)?;
    let to = native_path(destination)?;
    // SAFETY: Both pointers refer to live NUL-terminated Windows paths.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
