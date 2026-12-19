//! Reads completed-work evidence text.

use crate::{Runtime, RuntimeError};
use hull_core::{ArtifactRef, ContentHash, ProjectId, WorkEvidenceArtifactSelection};
use std::io::Read;

/// The largest saved evidence file Hull reads, text or not.
const MAX_EVIDENCE_BYTES: u64 = 16 * 1024 * 1024;

impl Runtime {
    /// Reads a saved evidence file for the file viewer: its path, record and verified bytes. A saved
    /// conversation comes back as its text, with the record's media type set to Markdown.
    ///
    /// # Errors
    /// Returns an error if access is denied or the evidence is unavailable, too large or changed.
    pub async fn work_evidence_file(
        &self,
        project: ProjectId,
        selection: WorkEvidenceArtifactSelection,
    ) -> Result<(std::path::PathBuf, ArtifactRef, Vec<u8>), RuntimeError> {
        let artifact = self
            .store_call(move |store| {
                store.get_work_evidence_artifact_for_user(&[project], selection)
            })
            .await?;
        let (path, mut artifact, bytes) = self.read_evidence_artifact(project, artifact).await?;
        if !is_conversation(project, &artifact) {
            return Ok((path, artifact, bytes));
        }
        // A saved conversation is one stored message: return its text as Markdown, not its JSON.
        let (_, text) = conversation_text(&bytes)?;
        artifact.media_type = Some("text/markdown".into());
        Ok((path, artifact, text.into_bytes()))
    }

    /// Reads an artifact of `project` whose bytes still match its recorded hash.
    async fn read_evidence_artifact(
        &self,
        project: ProjectId,
        artifact: ArtifactRef,
    ) -> Result<(std::path::PathBuf, ArtifactRef, Vec<u8>), RuntimeError> {
        if !crate::workflows::artifact_path_belongs_to_project(project, &artifact.path) {
            return Err(RuntimeError::WorkEvidenceArtifactRead);
        }
        let root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            let mut bytes = Vec::new();
            crate::workflows::open_artifact_file(&root, &artifact)
                .and_then(|file| {
                    file.take(MAX_EVIDENCE_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)
                })
                .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
            if bytes.len() as u64 > MAX_EVIDENCE_BYTES
                || ContentHash::sha256(&bytes) != artifact.content_hash
            {
                return Err(RuntimeError::WorkEvidenceArtifactRead);
            }
            Ok((root.join(artifact.path.as_str()), artifact, bytes))
        })
        .await
    }

    /// Reads an artifact selected from the trusted local host's project task snapshot.
    pub async fn work_evidence_artifact_text(
        &self,
        project: ProjectId,
        artifact: ArtifactRef,
    ) -> Result<(Option<String>, String), RuntimeError> {
        let (_, artifact, bytes) = self.read_evidence_artifact(project, artifact).await?;
        if artifact
            .media_type
            .as_deref()
            .is_some_and(|value| value.starts_with("text/"))
        {
            return String::from_utf8(bytes)
                .map(|text| (None, text))
                .map_err(|_| RuntimeError::WorkEvidenceArtifactRead);
        }
        if !is_conversation(project, &artifact) {
            return Err(RuntimeError::WorkEvidenceArtifactRead);
        }
        conversation_text(&bytes)
    }
}

/// Whether `artifact` is a saved conversation message of `project`.
fn is_conversation(project: ProjectId, artifact: &ArtifactRef) -> bool {
    artifact.media_type.as_deref() == Some("application/json")
        && artifact
            .path
            .as_str()
            .starts_with(&format!("{project}/work-evidence/"))
}

/// The sender label and joined text blocks of a saved conversation message.
fn conversation_text(bytes: &[u8]) -> Result<(Option<String>, String), RuntimeError> {
    let message: hull_core::Message =
        serde_json::from_slice(bytes).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let text = message
        .content()
        .iter()
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.is_empty() {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    Ok((message.sender_label().map(str::to_owned), text))
}
