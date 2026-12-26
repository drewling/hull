//! The editable root instruction file shared by every seat in a project.

use crate::prompt_context::MAX_INSTRUCTION_BYTES;
use crate::{Runtime, RuntimeError};
use hull_core::{ContentHash, ProjectId};
use std::io::{ErrorKind, Read};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static SAVE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectInstructions {
    pub text: Option<String>,
    pub path: PathBuf,
    pub revision: ContentHash,
}

impl Runtime {
    pub async fn project_instructions(
        &self,
        project: ProjectId,
    ) -> Result<ProjectInstructions, RuntimeError> {
        let root = self.project_root_path(project).await?;
        self.blocking_call(move || read(root)).await
    }

    pub async fn save_project_instructions(
        &self,
        project: ProjectId,
        text: String,
        expected_revision: ContentHash,
    ) -> Result<ProjectInstructions, RuntimeError> {
        if text.len() > MAX_INSTRUCTION_BYTES {
            return Err(RuntimeError::HullInstructionsTooLarge);
        }
        let root = self.project_root_path(project).await?;
        self.blocking_call(move || {
            let _guard = SAVE_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let current = read(root.clone())?;
            if current.revision != expected_revision {
                return Err(RuntimeError::HullInstructionsChanged);
            }
            crate::host_config::write_atomically(&current.path, text.as_bytes())
                .map_err(RuntimeError::HullInstructionsIo)?;
            read(root)
        })
        .await
    }
}

/// The root file seats load, so saving never adds an `AGENTS.md` that hides an existing one.
/// A `.claude` folder linked out of the project is not the project's: saving through it would
/// overwrite the user's own file.
fn source_path(root: &Path) -> PathBuf {
    let inside = |path: &PathBuf| {
        let real = |path: &Path| std::fs::canonicalize(path).ok();
        path.parent()
            .and_then(real)
            .zip(real(root))
            .is_some_and(|(folder, root)| folder.starts_with(root))
    };
    ["AGENTS.md", "CLAUDE.md", ".claude/CLAUDE.md"]
        .map(|name| root.join(name))
        .into_iter()
        .find(|path| path_exists_or_is_link(path) && inside(path))
        .unwrap_or_else(|| root.join("AGENTS.md"))
}

fn path_exists_or_is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn read(root: PathBuf) -> Result<ProjectInstructions, RuntimeError> {
    let path = source_path(&root);
    let bytes = read_source(&path)?;
    let revision = revision(&path, bytes.as_deref());
    let text = bytes.map(String::from_utf8).transpose().map_err(|error| {
        RuntimeError::HullInstructionsIo(std::io::Error::new(ErrorKind::InvalidData, error))
    })?;
    Ok(ProjectInstructions {
        text,
        path,
        revision,
    })
}

fn read_source(path: &Path) -> Result<Option<Vec<u8>>, RuntimeError> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(RuntimeError::HullInstructionsIo(error)),
    };
    let metadata = file.metadata().map_err(RuntimeError::HullInstructionsIo)?;
    if !metadata.is_file() {
        return Err(RuntimeError::HullInstructionsIo(std::io::Error::new(
            ErrorKind::InvalidData,
            "project instructions must be a regular file",
        )));
    }
    if metadata.len() > MAX_INSTRUCTION_BYTES as u64 {
        return Err(RuntimeError::HullInstructionsTooLarge);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref()
        .take(MAX_INSTRUCTION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(RuntimeError::HullInstructionsIo)?;
    if bytes.len() > MAX_INSTRUCTION_BYTES {
        return Err(RuntimeError::HullInstructionsTooLarge);
    }
    Ok(Some(bytes))
}

fn revision(path: &Path, bytes: Option<&[u8]>) -> ContentHash {
    let source = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut content = Vec::with_capacity(source.len() + 1 + bytes.map_or(0, <[u8]>::len));
    content.extend_from_slice(source.as_bytes());
    content.push(u8::from(bytes.is_some()));
    content.extend_from_slice(bytes.unwrap_or_default());
    ContentHash::sha256(&content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_changes_when_the_active_source_changes() {
        let root = tempfile::tempdir().unwrap();
        let missing = read(root.path().to_path_buf()).unwrap();
        std::fs::write(&missing.path, "").unwrap();
        assert_ne!(
            missing.revision,
            read(root.path().to_path_buf()).unwrap().revision
        );
        std::fs::remove_file(&missing.path).unwrap();
        std::fs::write(root.path().join("CLAUDE.md"), "same instructions").unwrap();
        let claude = read(root.path().to_path_buf()).unwrap();

        std::fs::write(root.path().join("AGENTS.md"), "same instructions").unwrap();
        let agents = read(root.path().to_path_buf()).unwrap();

        assert_ne!(claude.revision, agents.revision);
        assert!(agents.path.ends_with("AGENTS.md"));
    }

    #[test]
    fn oversized_project_instructions_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("AGENTS.md"),
            vec![b'x'; MAX_INSTRUCTION_BYTES + 1],
        )
        .unwrap();

        assert!(matches!(
            read(root.path().to_path_buf()),
            Err(RuntimeError::HullInstructionsTooLarge)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn project_instruction_reader_rejects_a_symlink() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("instructions.md");
        std::fs::write(&target, "outside").unwrap();
        symlink(target, root.path().join("AGENTS.md")).unwrap();

        assert!(read(root.path().to_path_buf()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_claude_folder_is_not_the_projects_instructions() {
        let root = tempfile::tempdir().unwrap();
        let personal = tempfile::tempdir().unwrap();
        std::fs::write(personal.path().join("CLAUDE.md"), "personal").unwrap();
        std::os::unix::fs::symlink(personal.path(), root.path().join(".claude")).unwrap();

        let instructions = read(root.path().to_path_buf()).unwrap();

        assert_eq!(instructions.text, None);
        assert!(instructions.path.ends_with("AGENTS.md"));
    }
}
