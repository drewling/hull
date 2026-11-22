use crate::{StoreError, cursor_signing::CursorKeyFile};
use hull_core::{
    ArtifactIntegrityCommitment, ArtifactRef, WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES,
    WorkEvidenceArtifactCursor, WorkEvidenceArtifactSelection,
    WorkEvidenceArtifactUnavailableReason,
};

const WORK_EVIDENCE_ARTIFACT_CURSOR_VERSION: u8 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep the authorized reference and cursor inline instead of allocating for every page."
)]
pub enum WorkEvidenceArtifactPageAuthorization {
    Page {
        artifact: ArtifactRef,
        byte_offset: u64,
        next_cursor: Option<WorkEvidenceArtifactCursor>,
    },
    Unavailable(WorkEvidenceArtifactUnavailableReason),
}

pub(super) fn authorize_evidence_artifact_page(
    selection: WorkEvidenceArtifactSelection,
    artifact: ArtifactRef,
    cursor: Option<&WorkEvidenceArtifactCursor>,
    key_file: Option<&CursorKeyFile>,
) -> Result<WorkEvidenceArtifactPageAuthorization, StoreError> {
    let Some(commitment) = artifact.integrity_commitment.as_ref() else {
        return Ok(WorkEvidenceArtifactPageAuthorization::Unavailable(
            WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment,
        ));
    };
    if commitment.version != 1 {
        return Ok(WorkEvidenceArtifactPageAuthorization::Unavailable(
            WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion,
        ));
    }
    if commitment.chunk_size_bytes != WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES {
        return Err(StoreError::MalformedRecord);
    }
    let byte_offset =
        validate_evidence_artifact_cursor(cursor, selection, &artifact, commitment, key_file)?;
    let remaining = commitment
        .total_bytes
        .checked_sub(byte_offset)
        .ok_or(StoreError::InvalidCursor)?;
    let next_offset = byte_offset
        .checked_add(u64::from(commitment.chunk_size_bytes).min(remaining))
        .ok_or(StoreError::MalformedRecord)?;
    let next_cursor = if next_offset < commitment.total_bytes {
        Some(next_evidence_artifact_cursor(
            selection,
            &artifact,
            commitment,
            next_offset,
            key_file.ok_or(StoreError::CursorSigningUnavailable)?,
        )?)
    } else {
        None
    };
    Ok(WorkEvidenceArtifactPageAuthorization::Page {
        artifact,
        byte_offset,
        next_cursor,
    })
}

fn validate_evidence_artifact_cursor(
    cursor: Option<&WorkEvidenceArtifactCursor>,
    selection: WorkEvidenceArtifactSelection,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
    key_file: Option<&CursorKeyFile>,
) -> Result<u64, StoreError> {
    let Some(cursor) = cursor else {
        return Ok(0);
    };
    let chunk_size = u64::from(commitment.chunk_size_bytes);
    if cursor.version != WORK_EVIDENCE_ARTIFACT_CURSOR_VERSION
        || cursor.selection != selection
        || cursor.artifact_content_hash != artifact.content_hash
        || cursor.merkle_root != commitment.merkle_root
        || cursor.byte_offset >= commitment.total_bytes
        || cursor.byte_offset % chunk_size != 0
    {
        return Err(StoreError::InvalidCursor);
    }
    let payload = unsigned_evidence_artifact_cursor_payload(cursor)?;
    key_file
        .ok_or(StoreError::CursorSigningUnavailable)?
        .verify_work_evidence_artifact(&payload, &cursor.mac)?;
    Ok(cursor.byte_offset)
}

fn next_evidence_artifact_cursor(
    selection: WorkEvidenceArtifactSelection,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
    byte_offset: u64,
    key_file: &CursorKeyFile,
) -> Result<WorkEvidenceArtifactCursor, StoreError> {
    let mut cursor = WorkEvidenceArtifactCursor {
        version: WORK_EVIDENCE_ARTIFACT_CURSOR_VERSION,
        selection,
        byte_offset,
        artifact_content_hash: artifact.content_hash.clone(),
        merkle_root: commitment.merkle_root.clone(),
        mac: String::new(),
    };
    let payload = unsigned_evidence_artifact_cursor_payload(&cursor)?;
    cursor.mac = key_file.sign_work_evidence_artifact(&payload)?;
    Ok(cursor)
}

fn unsigned_evidence_artifact_cursor_payload(
    cursor: &WorkEvidenceArtifactCursor,
) -> Result<Vec<u8>, StoreError> {
    let mut unsigned = cursor.clone();
    unsigned.mac.clear();
    Ok(serde_json::to_vec(&unsigned)?)
}
