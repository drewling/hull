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

impl Runtime {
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
        let _operation = self.begin_public_operation()?;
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
                Ok(WorkEvidenceArtifactRead::Unavailable(reason))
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
                    return Ok(WorkEvidenceArtifactRead::Unavailable(
                        WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment,
                    ));
                };
                if commitment.version != merkle::COMMITMENT_VERSION {
                    return Ok(WorkEvidenceArtifactRead::Unavailable(
                        WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion,
                    ));
                }
                let total_bytes = commitment.total_bytes;
                let artifact_root = self.inner.artifact_root.clone();
                let bytes = self
                    .blocking_call(move || {
                        index::read_verified_page(&artifact_root, &artifact, byte_offset)
                    })
                    .await?;
                Ok(WorkEvidenceArtifactRead::Page(WorkEvidenceArtifactPage {
                    selection,
                    byte_offset,
                    total_bytes,
                    bytes,
                    next_cursor,
                }))
            }
        }
    }
}
