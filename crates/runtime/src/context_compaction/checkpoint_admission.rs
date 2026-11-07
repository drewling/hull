use crate::read_checkpoint_artifact_beneath as read_checkpoint_artifact;
use crate::{CheckpointArtifactReadError, RuntimeError};
use hull_core::{
    AttemptId, ContentHash, Generation, Message, MessageId, ProjectId, ProjectRelativePath, RunId,
    SeatId, TokenUsage,
};
use hull_store::ContextCheckpointAdmission;
use std::path::{Path, PathBuf};

pub(super) const CHECKPOINT_FORMAT_VERSION: u32 = 1;
pub(super) const SUMMARY_PROMPT_VERSION: u32 = 1;

/// A summary candidate is immutable. It is admitted only when its covered source prefix still
/// matches the durable transcript being projected for this generation.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct SummaryCheckpoint {
    pub format_version: u32,
    pub project: ProjectId,
    pub seat: SeatId,
    /// Provenance only. A valid checkpoint can be reused after a new run or owner generation.
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub owner_generation: Generation,
    pub covered_message_count: usize,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub parent_checkpoint_hash: Option<ContentHash>,
    pub model: String,
    pub summary_version: u32,
    pub summary: Message,
    /// The provider may omit usage for a summary call. Missing usage stays unknown, not zero.
    pub summary_usage: Option<TokenUsage>,
}

impl SummaryCheckpoint {
    pub(super) fn new(input: NewCheckpointInput<'_>) -> Result<Self, RuntimeError> {
        let source_prefix_hash = hash_messages(input.source_prefix)?;
        Ok(Self {
            format_version: CHECKPOINT_FORMAT_VERSION,
            project: input.project,
            seat: input.seat,
            source_run: input.source_run,
            source_attempt: input.source_attempt,
            source_high_water: input.source_high_water,
            source_transcript_fingerprint: input.source_transcript_fingerprint,
            owner_generation: input.owner_generation,
            covered_message_count: input.source_prefix.len(),
            covered_through: input.source_prefix.last().map(Message::id),
            source_prefix_hash,
            parent_checkpoint_hash: input.parent_checkpoint_hash,
            model: input.model,
            summary_version: SUMMARY_PROMPT_VERSION,
            summary: input.summary,
            summary_usage: input.summary_usage,
        })
    }

    pub(super) fn content_hash(&self) -> Result<ContentHash, RuntimeError> {
        let bytes = serde_json::to_vec(self).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        Ok(ContentHash::sha256(&bytes))
    }
}

pub(super) struct NewCheckpointInput<'a> {
    pub project: ProjectId,
    pub seat: SeatId,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub owner_generation: Generation,
    pub source_prefix: &'a [Message],
    pub parent_checkpoint_hash: Option<ContentHash>,
    pub model: String,
    pub summary: Message,
    pub summary_usage: Option<TokenUsage>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CheckpointCandidate {
    pub checkpoint: SummaryCheckpoint,
    pub content_hash: ContentHash,
}

fn hash_messages(messages: &[Message]) -> Result<ContentHash, RuntimeError> {
    let bytes = serde_json::to_vec(messages).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
    Ok(ContentHash::sha256(&bytes))
}

pub(super) fn checkpoint_relative_path(
    checkpoint: &SummaryCheckpoint,
    content_hash: &ContentHash,
) -> Result<ProjectRelativePath, RuntimeError> {
    ProjectRelativePath::new(format!(
        "seats/{project}/{seat}/continuity/{content_hash}.json",
        project = checkpoint.project,
        seat = checkpoint.seat,
    ))
    .map_err(|_| RuntimeError::ArtifactWrite)
}

pub(super) fn read_admitted_summary_candidates(
    artifact_root: &Path,
    admissions: &[ContextCheckpointAdmission],
) -> Result<Vec<CheckpointCandidate>, RuntimeError> {
    read_admitted_checkpoint_files(artifact_root, admissions).map(|files| {
        files
            .into_iter()
            .map(|(_, candidate, _)| candidate)
            .collect()
    })
}

fn read_admitted_checkpoint_files(
    artifact_root: &Path,
    admissions: &[ContextCheckpointAdmission],
) -> Result<Vec<(ContextCheckpointAdmission, CheckpointCandidate, PathBuf)>, RuntimeError> {
    read_admitted_checkpoint_files_recoverable(artifact_root, admissions).map_err(|failure| {
        match failure {
            AdmittedCheckpointReadFailure::Invalid => RuntimeError::ContextCheckpointUnavailable,
            AdmittedCheckpointReadFailure::Unavailable(error) => error,
        }
    })
}

enum AdmittedCheckpointReadFailure {
    Invalid,
    Unavailable(RuntimeError),
}

fn read_admitted_checkpoint_files_recoverable(
    artifact_root: &Path,
    admissions: &[ContextCheckpointAdmission],
) -> Result<
    Vec<(ContextCheckpointAdmission, CheckpointCandidate, PathBuf)>,
    AdmittedCheckpointReadFailure,
> {
    let mut candidates = Vec::new();
    for admission in admissions {
        let current = checkpoint_relative_path_for_admission(admission)
            .map_err(AdmittedCheckpointReadFailure::Unavailable)?;
        let legacy = ProjectRelativePath::new(format!(
            "context-compaction/{}/{}/{}.json",
            admission.project, admission.seat, admission.checkpoint_hash
        ))
        .map_err(|_| {
            AdmittedCheckpointReadFailure::Unavailable(RuntimeError::ContextCheckpointUnavailable)
        })?;
        let mut selected = None;
        let mut unavailable = None;
        for relative in [&current, &legacy] {
            match read_checkpoint_candidate(artifact_root, relative, admission) {
                Ok(Some(candidate)) => {
                    selected = Some((relative.clone(), candidate));
                    break;
                }
                Ok(None) | Err(AdmittedCheckpointReadFailure::Invalid) => {}
                Err(AdmittedCheckpointReadFailure::Unavailable(error)) => {
                    unavailable.get_or_insert(error);
                }
            }
        }
        let Some((relative, candidate)) = selected else {
            if let Some(error) = unavailable {
                return Err(AdmittedCheckpointReadFailure::Unavailable(error));
            }
            return Err(AdmittedCheckpointReadFailure::Invalid);
        };
        candidates.push((
            admission.clone(),
            candidate,
            artifact_root.join(relative.as_str()),
        ));
    }
    Ok(candidates)
}

fn read_checkpoint_candidate(
    artifact_root: &Path,
    relative: &ProjectRelativePath,
    admission: &ContextCheckpointAdmission,
) -> Result<Option<CheckpointCandidate>, AdmittedCheckpointReadFailure> {
    let Some(bytes) = read_checkpoint_artifact(artifact_root, relative)
        .map_err(artifact_failure_for_admission)?
    else {
        return Ok(None);
    };
    let content_hash = ContentHash::sha256(&bytes);
    if content_hash != admission.checkpoint_hash {
        return Err(AdmittedCheckpointReadFailure::Invalid);
    }
    let checkpoint = serde_json::from_slice::<SummaryCheckpoint>(&bytes)
        .map_err(|_| AdmittedCheckpointReadFailure::Invalid)?;
    if !checkpoint_matches_admission(&checkpoint, admission) {
        return Err(AdmittedCheckpointReadFailure::Invalid);
    }
    Ok(Some(CheckpointCandidate {
        checkpoint,
        content_hash,
    }))
}

fn artifact_failure_for_admission(
    error: CheckpointArtifactReadError,
) -> AdmittedCheckpointReadFailure {
    match error {
        CheckpointArtifactReadError::Unsafe => AdmittedCheckpointReadFailure::Invalid,
        CheckpointArtifactReadError::Unavailable(error) => {
            AdmittedCheckpointReadFailure::Unavailable(error)
        }
    }
}

fn checkpoint_relative_path_for_admission(
    admission: &ContextCheckpointAdmission,
) -> Result<ProjectRelativePath, RuntimeError> {
    ProjectRelativePath::new(format!(
        "seats/{project}/{seat}/continuity/{checkpoint_hash}.json",
        project = admission.project,
        seat = admission.seat,
        checkpoint_hash = admission.checkpoint_hash,
    ))
    .map_err(|_| RuntimeError::ContextCheckpointUnavailable)
}

fn checkpoint_matches_admission(
    checkpoint: &SummaryCheckpoint,
    admission: &ContextCheckpointAdmission,
) -> bool {
    checkpoint.project == admission.project
        && checkpoint.seat == admission.seat
        && checkpoint.source_run == admission.source_run
        && checkpoint.source_attempt == admission.source_attempt
        && checkpoint.source_high_water == admission.source_high_water
        && checkpoint.source_transcript_fingerprint == admission.source_transcript_fingerprint
        && u64::try_from(checkpoint.covered_message_count).ok()
            == Some(admission.covered_message_count)
        && checkpoint.covered_through == admission.covered_through
        && checkpoint.source_prefix_hash == admission.source_prefix_hash
        && checkpoint.owner_generation == admission.owner_generation
        && checkpoint.format_version == admission.format_version
        && checkpoint.summary_version == admission.summary_version
        && checkpoint.parent_checkpoint_hash == admission.parent_hash
}
