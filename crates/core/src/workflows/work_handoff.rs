use crate::ArtifactRef;
use serde::{Deserialize, Serialize};

pub const MAX_HANDOFF_FIELD_BYTES: usize = 8 * 1024;
pub const MAX_HANDOFF_EVIDENCE_REFS: usize = 32;
pub const MAX_HANDOFF_CONTEXT_BYTES: usize = 64 * 1024;

/// Authored context and explicitly selected evidence pointers transferred to a successor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkHandoffContext {
    pub summary: String,
    pub next_action: String,
    pub evidence: Vec<ArtifactRef>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorkHandoffContextError {
    #[error("handoff summary and next action must be nonblank and contain no NUL bytes")]
    InvalidText,
    #[error("handoff summary or next action exceeds 8 KiB")]
    TextTooLong,
    #[error("handoff context contains too many or duplicate evidence references")]
    InvalidEvidence,
    #[error("serialized handoff context exceeds 64 KiB")]
    ContextTooLong,
}

impl WorkHandoffContext {
    /// Validates authored text and selected evidence limits while preserving the exact text.
    ///
    /// # Errors
    ///
    /// Returns an error for blank or NUL-containing text, oversize fields, duplicate evidence,
    /// too many references, or an oversize serialized context.
    pub fn validate(&self) -> Result<(), WorkHandoffContextError> {
        for value in [&self.summary, &self.next_action] {
            if value.trim().is_empty() || value.contains('\0') {
                return Err(WorkHandoffContextError::InvalidText);
            }
            if value.len() > MAX_HANDOFF_FIELD_BYTES {
                return Err(WorkHandoffContextError::TextTooLong);
            }
        }
        if self.evidence.len() > MAX_HANDOFF_EVIDENCE_REFS {
            return Err(WorkHandoffContextError::InvalidEvidence);
        }
        if self
            .evidence
            .iter()
            .enumerate()
            .any(|(index, reference)| self.evidence[..index].contains(reference))
        {
            return Err(WorkHandoffContextError::InvalidEvidence);
        }
        let encoded =
            serde_json::to_vec(self).map_err(|_| WorkHandoffContextError::ContextTooLong)?;
        if encoded.len() > MAX_HANDOFF_CONTEXT_BYTES {
            return Err(WorkHandoffContextError::ContextTooLong);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    
    






}
