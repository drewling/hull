//! Bounded authenticated reads for completed-work evidence artifacts.

mod index;
mod merkle;

use crate::{DecisionReadContext, Runtime, RuntimeError};
use hull_core::{
    WorkEvidenceArtifactCursor, WorkEvidenceArtifactPage, WorkEvidenceArtifactRead,
    WorkEvidenceArtifactSelection, WorkEvidenceArtifactUnavailableReason,
};
use hull_store::WorkEvidenceArtifactPageAuthorization;
pub(super) use merkle::{MerkleAccumulator, create_integrity_index};

const MAX_EVIDENCE_TEXT_BYTES: u64 = 16 * 1024 * 1024;

impl Runtime {
    /// Reads authenticated message or text-file evidence, returning its optional sender and text.
    ///
    /// # Errors
    /// Returns an error if access is denied, the evidence is unavailable or invalid, or the
    /// evidence exceeds 16 MiB or is not a supported text format.
    pub async fn work_evidence_text_for_user(
        &self,
        context: &DecisionReadContext,
        selection: WorkEvidenceArtifactSelection,
    ) -> Result<(Option<String>, String), RuntimeError> {
        let mut bytes = Vec::new();
        let mut cursor = None;
        let mut artifact = None;
        loop {
            let (response, page_artifact) = self
                .work_evidence_artifact_page(context, selection, cursor)
                .await?;
            let (WorkEvidenceArtifactRead::Page(page), Some(page_artifact)) =
                (response, page_artifact)
            else {
                return Err(RuntimeError::WorkEvidenceArtifactRead);
            };
            if page.total_bytes > MAX_EVIDENCE_TEXT_BYTES
                || artifact
                    .as_ref()
                    .is_some_and(|prior| prior != &page_artifact)
                || page.byte_offset != bytes.len() as u64
                || (page.bytes.is_empty() && page.next_cursor.is_some())
                || (bytes.len() as u64 + page.bytes.len() as u64) > page.total_bytes
            {
                return Err(RuntimeError::WorkEvidenceArtifactRead);
            }
            artifact = Some(page_artifact);
            bytes.extend(page.bytes);
            cursor = page.next_cursor;
            if cursor.is_none() {
                if bytes.len() as u64 != page.total_bytes {
                    return Err(RuntimeError::WorkEvidenceArtifactRead);
                }
                break;
            }
        }
        let artifact = artifact.ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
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
                .starts_with(&format!("{}/work-evidence/", selection.project))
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

    /// Reads one authenticated page of an outcome's evidence for a local user.
    ///
    /// Store authorization and exact evidence-index membership are rechecked for every page.
    /// Artifacts without a supported commitment return a typed unavailable result without file access.
    ///
    /// # Errors
    /// Returns a Store error for authorization, cursor, or outcome revision failures, or a generic
    /// evidence-read error when the stored artifact or proof index cannot be authenticated.
    pub async fn work_evidence_artifact_page_for_user(
        &self,
        context: &DecisionReadContext,
        selection: WorkEvidenceArtifactSelection,
        cursor: Option<WorkEvidenceArtifactCursor>,
    ) -> Result<WorkEvidenceArtifactRead, RuntimeError> {
        self.work_evidence_artifact_page(context, selection, cursor)
            .await
            .map(|(page, _)| page)
    }

    async fn work_evidence_artifact_page(
        &self,
        context: &DecisionReadContext,
        selection: WorkEvidenceArtifactSelection,
        cursor: Option<WorkEvidenceArtifactCursor>,
    ) -> Result<(WorkEvidenceArtifactRead, Option<hull_core::ArtifactRef>), RuntimeError> {
        let authorized_projects = context.authorized_projects.clone();
        let authorization = self
            .store_call(move |store| {
                store.get_work_evidence_artifact_page_for_user(
                    &authorized_projects,
                    selection,
                    cursor,
                )
            })
            .await?;
        match authorization {
            WorkEvidenceArtifactPageAuthorization::Unavailable(reason) => {
                Ok((WorkEvidenceArtifactRead::Unavailable(reason), None))
            }
            WorkEvidenceArtifactPageAuthorization::Page {
                artifact,
                byte_offset,
                next_cursor,
            } => {
                if !crate::workflows::artifact_path_belongs_to_project(
                    selection.project,
                    &artifact.path,
                ) {
                    return Err(RuntimeError::WorkEvidenceArtifactRead);
                }
                let Some(commitment) = artifact.integrity_commitment.as_ref() else {
                    return Ok((
                        WorkEvidenceArtifactRead::Unavailable(
                            WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment,
                        ),
                        None,
                    ));
                };
                if commitment.version != merkle::COMMITMENT_VERSION {
                    return Ok((
                        WorkEvidenceArtifactRead::Unavailable(
                            WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion,
                        ),
                        None,
                    ));
                }
                let total_bytes = commitment.total_bytes;
                let artifact_root = self.inner.artifact_root.clone();
                let artifact_for_read = artifact.clone();
                let bytes = self
                    .blocking_call(move || {
                        index::read_verified_page(&artifact_root, &artifact_for_read, byte_offset)
                    })
                    .await?;
                Ok((
                    WorkEvidenceArtifactRead::Page(WorkEvidenceArtifactPage {
                        selection,
                        byte_offset,
                        total_bytes,
                        bytes,
                        next_cursor,
                    }),
                    Some(artifact),
                ))
            }
        }
    }
}
