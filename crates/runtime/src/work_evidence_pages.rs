//! Reads completed-work evidence text.

use crate::{Runtime, RuntimeError};
use hull_core::{ArtifactRef, ContentHash, ProjectId, WorkEvidenceArtifactSelection};
use std::io::Read;

const MAX_EVIDENCE_TEXT_BYTES: u64 = 16 * 1024 * 1024;

impl Runtime {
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
        if !crate::workflows::artifact_path_belongs_to_project(project, &artifact.path) {
            return Err(RuntimeError::WorkEvidenceArtifactRead);
        }
        let root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            let path = root.join(artifact.path.as_str());
            let mut bytes = Vec::new();
            crate::workflows::open_artifact_file(&root, &artifact)
                .and_then(|file| {
                    file.take(MAX_EVIDENCE_TEXT_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)
                })
                .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
            if bytes.len() as u64 > MAX_EVIDENCE_TEXT_BYTES
                || ContentHash::sha256(&bytes) != artifact.content_hash
            {
                return Err(RuntimeError::WorkEvidenceArtifactRead);
            }
            Ok((path, artifact, bytes))
        })
        .await
    }

    /// Reads authenticated message or text-file evidence in the trusted local host's open project.
    /// The selection does not grant access to its project.
    ///
    /// # Errors
    /// Returns an error if access is denied, the evidence is unavailable or invalid, or the
    /// evidence exceeds 16 MiB or is not a supported text format.
    pub async fn work_evidence_text(
        &self,
        project: hull_core::ProjectId,
        selection: WorkEvidenceArtifactSelection,
    ) -> Result<(Option<String>, String), RuntimeError> {
        let artifact = self
            .store_call(move |store| {
                store.get_work_evidence_artifact_for_user(&[project], selection)
            })
            .await?;
        self.work_evidence_artifact_text(project, artifact).await
    }

    /// Reads an artifact selected from the trusted local host's project task snapshot.
    pub async fn work_evidence_artifact_text(
        &self,
        project: ProjectId,
        artifact: ArtifactRef,
    ) -> Result<(Option<String>, String), RuntimeError> {
        if !crate::workflows::artifact_path_belongs_to_project(project, &artifact.path) {
            return Err(RuntimeError::WorkEvidenceArtifactRead);
        }
        let artifact_root = self.inner.artifact_root.clone();
        let (artifact, bytes) = self
            .blocking_call(move || {
                let mut bytes = Vec::new();
                crate::workflows::open_artifact_file(&artifact_root, &artifact)
                    .and_then(|file| {
                        file.take(MAX_EVIDENCE_TEXT_BYTES + 1)
                            .read_to_end(&mut bytes)
                            .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)
                    })
                    .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
                if bytes.len() as u64 > MAX_EVIDENCE_TEXT_BYTES
                    || ContentHash::sha256(&bytes) != artifact.content_hash
                {
                    return Err(RuntimeError::WorkEvidenceArtifactRead);
                }
                Ok((artifact, bytes))
            })
            .await?;
        if artifact
            .media_type
            .as_deref()
            .is_some_and(|value| value.starts_with("text/"))
        {
            return String::from_utf8(bytes)
                .map(|text| (None, text))
                .map_err(|_| RuntimeError::WorkEvidenceArtifactRead);
        }
        if artifact.media_type.as_deref() != Some("application/json")
            || !artifact
                .path
                .as_str()
                .starts_with(&format!("{}/work-evidence/", project))
        {
            return Err(RuntimeError::WorkEvidenceArtifactRead);
        }
        let message: hull_core::Message =
            serde_json::from_slice(&bytes).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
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
}
