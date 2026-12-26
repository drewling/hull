//! The user's Hull-wide instructions: `AGENTS.md` under the Hull data directory.

use crate::{PromptId, Runtime, RuntimeError};
use hull_core::ContentHash;
use std::path::PathBuf;

/// The current Hull-wide instructions. `text` is `None` when no override exists and the default applies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HullInstructions {
    pub text: Option<String>,
    pub path: PathBuf,
    /// Hash of the file bytes (of nothing when missing). Pass it back to save.
    pub revision: ContentHash,
}

impl From<crate::Prompt> for HullInstructions {
    fn from(prompt: crate::Prompt) -> Self {
        Self {
            text: prompt.edited,
            path: prompt.path,
            revision: prompt.revision,
        }
    }
}

impl Runtime {
    /// Reads the Hull-wide instructions that apply to every seat and to Hull chat.
    ///
    /// # Errors
    /// Returns an error when the file is unreadable or not UTF-8.
    pub async fn hull_instructions(&self) -> Result<HullInstructions, RuntimeError> {
        let prompts = self.prompts().await?;
        prompts
            .into_iter()
            .find(|prompt| prompt.id == PromptId::Instructions)
            .map(Into::into)
            .ok_or(RuntimeError::StoreWorkerFailed)
    }

    /// Replaces the Hull-wide instructions. Blank text removes the override so the default applies.
    ///
    /// # Errors
    /// Returns the errors of [`Runtime::save_prompt`].
    pub async fn save_hull_instructions(
        &self,
        text: String,
        expected_revision: ContentHash,
    ) -> Result<HullInstructions, RuntimeError> {
        self.save_prompt(PromptId::Instructions, text, expected_revision)
            .await
            .map(Into::into)
    }
}
