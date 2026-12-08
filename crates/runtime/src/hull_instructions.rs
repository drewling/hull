//! The user's Hull-wide instructions: `AGENTS.md` under the Hull data directory.

use crate::prompt_context::MAX_INSTRUCTION_BYTES;
use crate::{Runtime, RuntimeError};
use hull_core::ContentHash;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Mutex;

const FILE_NAME: &str = "AGENTS.md";

/// Serializes read-compare-write so two saves cannot both pass the same revision check.
static SAVE_LOCK: Mutex<()> = Mutex::new(());

/// The current Hull-wide instructions. `text` is `None` when no override exists and the default applies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HullInstructions {
    pub text: Option<String>,
    pub path: PathBuf,
    /// Hash of the file bytes (of nothing when missing). Pass it back to save.
    pub revision: ContentHash,
}

impl Runtime {
    pub(crate) fn global_instructions_dir(&self) -> Option<PathBuf> {
        self.inner
            .hook_config_paths
            .as_ref()
            .map(|paths| paths.user_data_dir.clone())
            .or_else(|| self.inner.artifact_root.parent().map(PathBuf::from))
    }

    /// Reads the Hull-wide instructions that apply to every seat and to Hull chat.
    ///
    /// # Errors
    /// Returns an error when the file is unreadable or not UTF-8.
    pub async fn hull_instructions(&self) -> Result<HullInstructions, RuntimeError> {
        let path = self.hull_instructions_path()?;
        self.blocking_call(move || read(path)).await
    }

    /// Replaces the Hull-wide instructions. Blank text removes the override so the default applies.
    /// Takes effect on the next run.
    ///
    /// # Errors
    /// Returns [`RuntimeError::HullInstructionsChanged`] when `expected_revision` is stale and
    /// [`RuntimeError::HullInstructionsTooLarge`] above the instruction budget.
    pub async fn save_hull_instructions(
        &self,
        text: String,
        expected_revision: ContentHash,
    ) -> Result<HullInstructions, RuntimeError> {
        if text.len() > MAX_INSTRUCTION_BYTES {
            return Err(RuntimeError::HullInstructionsTooLarge);
        }
        let path = self.hull_instructions_path()?;
        self.blocking_call(move || {
            let _guard = SAVE_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if read(path.clone())?.revision != expected_revision {
                return Err(RuntimeError::HullInstructionsChanged);
            }
            if text.trim().is_empty() {
                match std::fs::remove_file(&path) {
                    Err(error) if error.kind() != ErrorKind::NotFound => {
                        return Err(RuntimeError::HullInstructionsIo(error));
                    }
                    _ => {}
                }
            } else {
                crate::host_config::write_atomically(&path, text.as_bytes())
                    .map_err(RuntimeError::HullInstructionsIo)?;
            }
            read(path)
        })
        .await
    }

    fn hull_instructions_path(&self) -> Result<PathBuf, RuntimeError> {
        self.global_instructions_dir()
            .map(|dir| dir.join(FILE_NAME))
            .ok_or_else(|| {
                RuntimeError::HullInstructionsIo(std::io::Error::new(
                    ErrorKind::NotFound,
                    "no Hull data directory",
                ))
            })
    }
}

fn read(path: PathBuf) -> Result<HullInstructions, RuntimeError> {
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(RuntimeError::HullInstructionsIo(error)),
    };
    let revision = ContentHash::sha256(bytes.as_deref().unwrap_or_default());
    let text = bytes.map(String::from_utf8).transpose().map_err(|error| {
        RuntimeError::HullInstructionsIo(std::io::Error::new(ErrorKind::InvalidData, error))
    })?;
    Ok(HullInstructions {
        text,
        path,
        revision,
    })
}
