//! The editable root instruction file shared by every seat in a project.

use crate::prompt_context::{MAX_INSTRUCTION_BYTES, project_root};
use crate::{Runtime, RuntimeError};
use hull_core::{ContentHash, ProjectId};
use std::io::ErrorKind;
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
        let roster = self.project_roster_internal(project, 1).await?;
        let root = project_root(self, &roster.project).await?;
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
        let roster = self.project_roster_internal(project, 1).await?;
        let root = project_root(self, &roster.project).await?;
        self.blocking_call(move || {
            let _guard = SAVE_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if read(root.clone())?.revision != expected_revision {
                return Err(RuntimeError::HullInstructionsChanged);
            }
            crate::host_config::write_atomically(&source_path(&root), text.as_bytes())
                .map_err(RuntimeError::HullInstructionsIo)?;
            read(root)
        })
        .await
    }
}

fn source_path(root: &Path) -> PathBuf {
    let agents = root.join("AGENTS.md");
    if agents.exists() || !root.join("CLAUDE.md").exists() {
        agents
    } else {
        root.join("CLAUDE.md")
    }
}

fn read(root: PathBuf) -> Result<ProjectInstructions, RuntimeError> {
    let path = source_path(&root);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(RuntimeError::HullInstructionsIo(error)),
    };
    let revision = ContentHash::sha256(bytes.as_deref().unwrap_or_default());
    let text = bytes.map(String::from_utf8).transpose().map_err(|error| {
        RuntimeError::HullInstructionsIo(std::io::Error::new(ErrorKind::InvalidData, error))
    })?;
    Ok(ProjectInstructions {
        text,
        path,
        revision,
    })
}
