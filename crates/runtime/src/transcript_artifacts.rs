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
pub(crate) fn verify_private_artifact_beneath(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    expected_hash: &ContentHash,
    identity: PrivateArtifactIdentity,
) -> Result<(), RuntimeError> {
    #[cfg(unix)]
    {
        checkpoint_artifact::verify_beneath(artifact_root, relative_path, expected_hash, identity)
    }
    #[cfg(not(unix))]
    {
        let _ = (artifact_root, relative_path, expected_hash, identity);
        Err(RuntimeError::ArtifactWrite)
    }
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
mod checkpoint_artifact {
    use super::{
        CheckpointArtifactReadError, PrivateArtifactIdentity, RuntimeError, artifact_write_cause,
    };
    use std::{
        ffi::{CString, OsStr},
        fs::{self, File},
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            },
        },
        path::{Component, Path},
    };

    fn c_name(name: &OsStr) -> Result<CString, RuntimeError> {
        CString::new(name.as_bytes()).map_err(|_| RuntimeError::ArtifactWrite)
    }

    fn open_directory_at(parent: &File, name: &OsStr) -> Result<File, RuntimeError> {
        let name = c_name(name)?;
        let descriptor = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(artifact_write_cause(std::io::Error::last_os_error()));
        }
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }

    fn check_private_directory(directory: &File) -> Result<(), RuntimeError> {
        use std::os::unix::fs::PermissionsExt;
        let metadata = directory.metadata().map_err(artifact_write_cause)?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        Ok(())
    }

    fn create_or_open_private_directory(parent: &File, name: &OsStr) -> Result<File, RuntimeError> {
        let name_c = c_name(name)?;
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name_c.as_ptr(), 0o700) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(artifact_write_cause(error));
            }
        }
        let directory = open_directory_at(parent, name)?;
        check_private_directory(&directory)?;
        Ok(directory)
    }

    fn open_artifact_root(root: &Path) -> Result<(std::path::PathBuf, File), RuntimeError> {
        if !root.is_absolute() {
            return Err(RuntimeError::ArtifactWrite);
        }
        let canonical_root = fs::canonicalize(root).map_err(artifact_write_cause)?;
        let mut directory = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open("/")
            .map_err(artifact_write_cause)?;
        for component in canonical_root.components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(name) => {
                    directory = open_directory_at(&directory, name)?;
                }
                Component::Prefix(_) | Component::ParentDir => {
                    return Err(RuntimeError::ArtifactWrite);
                }
            }
        }
        Ok((canonical_root, directory))
    }

    fn open_or_create_temporary(parent: &File, name: &CString) -> Result<File, RuntimeError> {
        let descriptor = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if descriptor < 0 {
            return Err(artifact_write_cause(std::io::Error::last_os_error()));
        }
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }

    fn inode(metadata: &fs::Metadata) -> (u64, u64) {
        (metadata.dev(), metadata.ino())
    }

    fn checkpoint_components(
        relative_path: &hull_core::ProjectRelativePath,
    ) -> Result<(Vec<std::ffi::OsString>, std::ffi::OsString), RuntimeError> {
        let components = Path::new(relative_path.as_str())
            .components()
            .map(|component| match component {
                Component::Normal(name) => Ok(name.to_os_string()),
                _ => Err(RuntimeError::ArtifactWrite),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (file_name, directories) =
            components.split_last().ok_or(RuntimeError::ArtifactWrite)?;
        Ok((directories.to_vec(), file_name.clone()))
    }

    fn open_directory_chain(
        mut directory: File,
        names: &[std::ffi::OsString],
        create: bool,
    ) -> Result<File, RuntimeError> {
        for name in names {
            directory = if create {
                create_or_open_private_directory(&directory, name)?
            } else {
                open_directory_at(&directory, name)?
            };
            check_private_directory(&directory)?;
        }
        Ok(directory)
    }

    fn open_private_file(directory: &File, name: &CString) -> Result<File, RuntimeError> {
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(artifact_write_cause(std::io::Error::last_os_error()));
        }
        let file = unsafe { File::from_raw_fd(descriptor) };
        let metadata = file.metadata().map_err(artifact_write_cause)?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o777 != 0o600
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        Ok(file)
    }

    fn existing_file_matches(
        directory: &File,
        name: &CString,
        expected: &[u8],
    ) -> Result<Option<(u64, u64)>, RuntimeError> {
        let mut existing = match open_private_file(directory, name) {
            Ok(file) => file,
            Err(RuntimeError::ArtifactWriteCause(source))
                if source
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let metadata = existing.metadata().map_err(artifact_write_cause)?;
        let identity = inode(&metadata);
        let mut bytes = Vec::new();
        existing
            .read_to_end(&mut bytes)
            .map_err(artifact_write_cause)?;
        if bytes == expected {
            Ok(Some(identity))
        } else {
            Err(RuntimeError::ArtifactWrite)
        }
    }

    fn publish_file(
        directory: &File,
        file_name: &CString,
        bytes: &[u8],
        before_publish: impl FnOnce(),
    ) -> Result<(u64, u64), RuntimeError> {
        let temporary_name = CString::new(format!(".checkpoint-{}.tmp", hull_core::RunId::new()))
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        let mut temporary = open_or_create_temporary(directory, &temporary_name)?;
        let result = (|| {
            temporary.write_all(bytes).map_err(artifact_write_cause)?;
            temporary.sync_all().map_err(artifact_write_cause)?;
            let temporary_identity = inode(&temporary.metadata().map_err(artifact_write_cause)?);
            before_publish();
            if unsafe {
                libc::linkat(
                    directory.as_raw_fd(),
                    temporary_name.as_ptr(),
                    directory.as_raw_fd(),
                    file_name.as_ptr(),
                    0,
                )
            } != 0
            {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    if let Some(existing) = existing_file_matches(directory, file_name, bytes)? {
                        return Ok(existing);
                    }
                    return Err(RuntimeError::ArtifactWrite);
                }
                return Err(artifact_write_cause(error));
            }
            let published = open_private_file(directory, file_name)?;
            let published_identity = inode(&published.metadata().map_err(artifact_write_cause)?);
            if published_identity != temporary_identity {
                return Err(RuntimeError::ArtifactWrite);
            }
            Ok(published_identity)
        })();
        unsafe {
            libc::unlinkat(directory.as_raw_fd(), temporary_name.as_ptr(), 0);
        }
        directory.sync_all().map_err(artifact_write_cause)?;
        result
    }

    fn verify_reachable(
        artifact_root: &Path,
        directory_names: &[std::ffi::OsString],
        file_name: &CString,
        expected_hash: &hull_core::ContentHash,
        identity: PrivateArtifactIdentity,
    ) -> Result<(), RuntimeError> {
        let (canonical_root, root) = open_artifact_root(artifact_root)?;
        if inode(&root.metadata().map_err(artifact_write_cause)?)
            != (identity.root_device, identity.root_inode)
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        let directory = open_directory_chain(root, directory_names, false)?;
        if inode(&directory.metadata().map_err(artifact_write_cause)?)
            != (identity.parent_device, identity.parent_inode)
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        let mut file = open_private_file(&directory, file_name)?;
        if inode(&file.metadata().map_err(artifact_write_cause)?)
            != (identity.file_device, identity.file_inode)
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        let mut actual = Vec::new();
        file.read_to_end(&mut actual)
            .map_err(artifact_write_cause)?;
        if &hull_core::ContentHash::sha256(&actual) != expected_hash {
            return Err(RuntimeError::ArtifactWrite);
        }
        let (reopened_root_path, reopened_root) = open_artifact_root(artifact_root)?;
        if canonical_root != reopened_root_path
            || inode(&reopened_root.metadata().map_err(artifact_write_cause)?)
                != (identity.root_device, identity.root_inode)
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        Ok(())
    }

    fn private_identity(
        root: &File,
        parent: &File,
        file: &File,
    ) -> Result<PrivateArtifactIdentity, RuntimeError> {
        let (root_device, root_inode) = inode(&root.metadata().map_err(artifact_write_cause)?);
        let (parent_device, parent_inode) =
            inode(&parent.metadata().map_err(artifact_write_cause)?);
        let (file_device, file_inode) = inode(&file.metadata().map_err(artifact_write_cause)?);
        Ok(PrivateArtifactIdentity {
            root_device,
            root_inode,
            parent_device,
            parent_inode,
            file_device,
            file_inode,
        })
    }

    pub(super) fn write_beneath(
        artifact_root: &Path,
        relative_path: &hull_core::ProjectRelativePath,
        bytes: &[u8],
        after_parent_open: impl FnOnce(),
        before_publish: impl FnOnce(),
        after_publish: impl FnOnce(),
    ) -> Result<PrivateArtifactIdentity, RuntimeError> {
        let (directory_names, file_name) = checkpoint_components(relative_path)?;
        let (_root_path, root) = open_artifact_root(artifact_root)?;
        let directory = open_directory_chain(
            root.try_clone().map_err(artifact_write_cause)?,
            &directory_names,
            true,
        )?;
        check_private_directory(&directory)?;
        let file_name = c_name(&file_name)?;
        after_parent_open();
        let Some(existing_identity) = existing_file_matches(&directory, &file_name, bytes)? else {
            // Do not write into a directory which has already been detached from its configured root.
            let root_identity = inode(&root.metadata().map_err(artifact_write_cause)?);
            let parent_identity = inode(&directory.metadata().map_err(artifact_write_cause)?);
            verify_directory_reachable(
                artifact_root,
                &directory_names,
                root_identity,
                parent_identity,
            )?;
            let file_identity = publish_file(&directory, &file_name, bytes, before_publish)?;
            after_publish();
            let identity = private_identity_for_ids(root_identity, parent_identity, file_identity);
            verify_reachable(
                artifact_root,
                &directory_names,
                &file_name,
                &hull_core::ContentHash::sha256(bytes),
                identity,
            )?;
            directory.sync_all().map_err(artifact_write_cause)?;
            return Ok(identity);
        };
        // Existing content-addressed files are reusable only if the normal path still reaches
        // the same root, parent and file. The check is repeated by Runtime immediately before
        // the SQLite admission transaction.
        let identity = private_identity(
            &root,
            &directory,
            &open_private_file(&directory, &file_name)?,
        )?;
        if (identity.file_device, identity.file_inode) != existing_identity {
            return Err(RuntimeError::ArtifactWrite);
        }
        verify_reachable(
            artifact_root,
            &directory_names,
            &file_name,
            &hull_core::ContentHash::sha256(bytes),
            identity,
        )?;
        Ok(identity)
    }

    fn private_identity_for_ids(
        (root_device, root_inode): (u64, u64),
        (parent_device, parent_inode): (u64, u64),
        (file_device, file_inode): (u64, u64),
    ) -> PrivateArtifactIdentity {
        PrivateArtifactIdentity {
            root_device,
            root_inode,
            parent_device,
            parent_inode,
            file_device,
            file_inode,
        }
    }

    fn verify_directory_reachable(
        artifact_root: &Path,
        directory_names: &[std::ffi::OsString],
        root_identity: (u64, u64),
        parent_identity: (u64, u64),
    ) -> Result<(), RuntimeError> {
        let (_, root) = open_artifact_root(artifact_root)?;
        if inode(&root.metadata().map_err(artifact_write_cause)?) != root_identity {
            return Err(RuntimeError::ArtifactWrite);
        }
        let parent = open_directory_chain(root, directory_names, false)?;
        if inode(&parent.metadata().map_err(artifact_write_cause)?) != parent_identity {
            return Err(RuntimeError::ArtifactWrite);
        }
        Ok(())
    }

    pub(super) fn verify_beneath(
        artifact_root: &Path,
        relative_path: &hull_core::ProjectRelativePath,
        expected_hash: &hull_core::ContentHash,
        identity: PrivateArtifactIdentity,
    ) -> Result<(), RuntimeError> {
        let (directory_names, file_name) = checkpoint_components(relative_path)?;
        verify_reachable(
            artifact_root,
            &directory_names,
            &c_name(&file_name)?,
            expected_hash,
            identity,
        )
    }

    mod read;

    pub(super) fn read_beneath_classified(
        artifact_root: &Path,
        relative_path: &hull_core::ProjectRelativePath,
    ) -> Result<Option<Vec<u8>>, CheckpointArtifactReadError> {
        read::read_beneath_classified(artifact_root, relative_path)
    }

    fn is_not_found(error: &RuntimeError) -> bool {
        matches!(error, RuntimeError::ArtifactWriteCause(source)
            if source.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound))
    }

    fn is_definitively_unsafe(error: &RuntimeError) -> bool {
        match error {
            RuntimeError::ArtifactWrite => true,
            RuntimeError::ArtifactWriteCause(source) => source
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error)
                .is_some_and(|code| code == libc::ELOOP || code == libc::ENOTDIR),
            _ => false,
        }
    }

    #[cfg(test)]
    pub(super) fn read_beneath_with(
        artifact_root: &Path,
        relative_path: &hull_core::ProjectRelativePath,
        after_open: impl FnOnce(),
    ) -> Result<Option<Vec<u8>>, RuntimeError> {
        let (directory_names, file_name) = checkpoint_components(relative_path)?;
        let (_, root) = open_artifact_root(artifact_root).map_err(checkpoint_read_cause)?;
        let directory = match open_directory_chain(
            root.try_clone().map_err(checkpoint_read_cause)?,
            &directory_names,
            false,
        ) {
            Ok(directory) => directory,
            Err(RuntimeError::ArtifactWriteCause(source))
                if source
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(checkpoint_read_cause(error)),
        };
        let file_name = c_name(&file_name).map_err(checkpoint_read_cause)?;
        let mut file = match open_private_file(&directory, &file_name) {
            Ok(file) => file,
            Err(RuntimeError::ArtifactWriteCause(source))
                if source
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(checkpoint_read_cause(error)),
        };
        let identity = private_identity(&root, &directory, &file).map_err(checkpoint_read_cause)?;
        after_open();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(checkpoint_read_cause)?;
        verify_reachable(
            artifact_root,
            &directory_names,
            &file_name,
            &hull_core::ContentHash::sha256(&bytes),
            identity,
        )
        .map_err(checkpoint_read_cause)?;
        Ok(Some(bytes))
    }

    fn checkpoint_read_cause(
        error: impl std::error::Error + Send + Sync + 'static,
    ) -> RuntimeError {
        RuntimeError::ContextCheckpointUnavailableCause(Box::new(error))
    }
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
mod tests {
    use super::{
        image_artifacts, read_private_artifact_beneath_with, read_transcript, write_artifact,
        write_private_artifact_beneath_after_publish,
        write_private_artifact_beneath_before_publish, write_private_artifact_beneath_with,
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
        let identity = super::write_private_artifact_beneath(
            directory.path(),
            &relative,
            b"private checkpoint",
        )
        .unwrap();
        super::verify_private_artifact_beneath(
            directory.path(),
            &relative,
            &ContentHash::sha256(b"private checkpoint"),
            identity,
        )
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
        let relative = ProjectRelativePath::new("context-compaction/project/seat/checkpoint.json")
            .expect("legacy checkpoint path");
        super::write_private_artifact_beneath(artifact_root.path(), &relative, b"checkpoint")
            .expect("write private checkpoint");
        let continuity = artifact_root.path().join("context-compaction/project/seat");
        let moved = continuity.with_file_name("seat-opened");

        let result = read_private_artifact_beneath_with(artifact_root.path(), &relative, || {
            fs::rename(&continuity, &moved).expect("move opened legacy directory");
            symlink(outside.path(), &continuity).expect("replace legacy path with symlink");
        });

        assert!(result.is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
