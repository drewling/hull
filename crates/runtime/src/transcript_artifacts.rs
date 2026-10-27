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
    write_artifact_unrestricted(final_path, bytes)
}

/// Publish an immutable private artifact below an artifact root without resolving any
/// user-replaceable path component after it has been opened.
pub(crate) fn write_private_artifact_beneath(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
) -> Result<(), RuntimeError> {
    write_private_artifact_beneath_with(artifact_root, relative_path, bytes, || {})
}

fn write_private_artifact_beneath_with(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
    after_parent_open: impl FnOnce(),
) -> Result<(), RuntimeError> {
    #[cfg(unix)]
    {
        checkpoint_artifact::write_beneath(artifact_root, relative_path, bytes, after_parent_open)
    }
    #[cfg(not(unix))]
    {
        let _ = (artifact_root, relative_path, bytes, after_parent_open);
        Err(RuntimeError::ArtifactWrite)
    }
}

#[cfg(unix)]
mod checkpoint_artifact {
    use super::{RuntimeError, artifact_write_cause};
    use std::{
        ffi::{CString, OsStr},
        fs::{self, File},
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{ffi::OsStrExt, fs::OpenOptionsExt},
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

    fn create_or_open_private_directory(parent: &File, name: &OsStr) -> Result<File, RuntimeError> {
        let name_c = c_name(name)?;
        let created = unsafe { libc::mkdirat(parent.as_raw_fd(), name_c.as_ptr(), 0o700) } == 0;
        if !created {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(artifact_write_cause(error));
            }
        }
        let directory = open_directory_at(parent, name)?;
        if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } != 0 {
            return Err(artifact_write_cause(std::io::Error::last_os_error()));
        }
        Ok(directory)
    }

    fn open_artifact_root(root: &Path) -> Result<File, RuntimeError> {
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
        Ok(directory)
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

    fn existing_file_matches(
        directory: &File,
        name: &CString,
        expected: &[u8],
    ) -> Result<bool, RuntimeError> {
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(false);
            }
            return Err(artifact_write_cause(error));
        }
        let mut existing = unsafe { File::from_raw_fd(descriptor) };
        let metadata = existing.metadata().map_err(artifact_write_cause)?;
        if !metadata.is_file() {
            return Err(RuntimeError::ArtifactWrite);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o777 != 0o600 {
                return Err(RuntimeError::ArtifactWrite);
            }
        }
        let mut bytes = Vec::new();
        existing
            .read_to_end(&mut bytes)
            .map_err(artifact_write_cause)?;
        if bytes == expected {
            Ok(true)
        } else {
            Err(RuntimeError::ArtifactWrite)
        }
    }

    fn publish_file(
        directory: &File,
        file_name: &CString,
        bytes: &[u8],
    ) -> Result<(), RuntimeError> {
        let temporary_name = CString::new(format!(".checkpoint-{}.tmp", hull_core::RunId::new()))
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        let mut temporary = open_or_create_temporary(directory, &temporary_name)?;
        let result = (|| {
            temporary.write_all(bytes).map_err(artifact_write_cause)?;
            temporary.sync_all().map_err(artifact_write_cause)?;
            if unsafe {
                libc::renameat(
                    directory.as_raw_fd(),
                    temporary_name.as_ptr(),
                    directory.as_raw_fd(),
                    file_name.as_ptr(),
                )
            } != 0
            {
                return Err(artifact_write_cause(std::io::Error::last_os_error()));
            }
            let descriptor = unsafe {
                libc::openat(
                    directory.as_raw_fd(),
                    file_name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if descriptor < 0 {
                return Err(artifact_write_cause(std::io::Error::last_os_error()));
            }
            let mut published = unsafe { std::fs::File::from_raw_fd(descriptor) };
            let metadata = published.metadata().map_err(artifact_write_cause)?;
            if !metadata.is_file() {
                return Err(RuntimeError::ArtifactWrite);
            }
            let mut published_bytes = Vec::new();
            published
                .read_to_end(&mut published_bytes)
                .map_err(artifact_write_cause)?;
            if published_bytes != bytes {
                return Err(RuntimeError::ArtifactWrite);
            }
            directory.sync_all().map_err(artifact_write_cause)?;
            Ok(())
        })();
        if result.is_err() {
            unsafe {
                libc::unlinkat(directory.as_raw_fd(), temporary_name.as_ptr(), 0);
            }
        }
        result
    }

    pub(super) fn write_beneath(
        artifact_root: &Path,
        relative_path: &hull_core::ProjectRelativePath,
        bytes: &[u8],
        after_parent_open: impl FnOnce(),
    ) -> Result<(), RuntimeError> {
        let components = Path::new(relative_path.as_str())
            .components()
            .map(|component| match component {
                Component::Normal(name) => Ok(name.to_os_string()),
                _ => Err(RuntimeError::ArtifactWrite),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (file_name, directories) =
            components.split_last().ok_or(RuntimeError::ArtifactWrite)?;
        let mut directory = open_artifact_root(artifact_root)?;
        for name in directories {
            directory = create_or_open_private_directory(&directory, name)?;
        }
        let file_name = c_name(file_name)?;
        after_parent_open();
        if existing_file_matches(&directory, &file_name, bytes)? {
            return Ok(());
        }
        // Publication stays anchored to the opened parent even if a path component is replaced.
        publish_file(&directory, &file_name, bytes)
    }
}

fn write_artifact_unrestricted(final_path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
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
    use super::{read_transcript, write_artifact, write_private_artifact_beneath_with};
    use crate::RuntimeError;
    use hull_core::{ContentHash, Message, ProjectRelativePath};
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

        write_private_artifact_beneath_with(
            artifact_root.path(),
            &relative,
            b"sensitive summary",
            || {
                fs::rename(&continuity, &moved).expect("move opened directory within root");
                symlink(outside.path(), &continuity).expect("replace path with outside symlink");
            },
        )
        .expect("write through already-open parent descriptor");

        assert_eq!(
            fs::read(moved.join("checkpoint.json")).expect("artifact in opened directory"),
            b"sensitive summary"
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
