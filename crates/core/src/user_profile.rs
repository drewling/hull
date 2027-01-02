use crate::{DecisionId, EventId, Timestamp};
use serde::{Deserialize, Serialize};

/// The complete learned profile and its evidence share this byte budget.
pub const USER_PROFILE_MAX_BYTES: usize = 16 * 1024;
pub const USER_PROFILE_MAX_EVIDENCE: usize = 64;
/// Maximum UTF-8 bytes in a correction from Settings > Learned.
pub const PROFILE_CORRECTION_MAX_BYTES: usize = 1024;
/// The most a rewritten profile text may take, in UTF-8 bytes after JSON escaping.
pub const USER_PROFILE_MAX_TEXT_BYTES: usize = 2048;
/// An explicit user action against one previously automatic answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserCorrection {
    pub decision: DecisionId,
    pub profile_revision: u64,
    pub text: String,
}

/// A paused profile does not retain a correction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserCorrectionOutcome {
    Recorded,
    LearningPaused,
    InsufficientSpace,
}

/// Why an evidence row was retained.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "decision", rename_all = "snake_case")]
pub enum ProfileEvidenceSource {
    Answer(DecisionId),
    /// Something the user said was wrong. One told to Hull in chat has no decision, so its ID
    /// is new: another kind would stop older builds reading the profile.
    Override(DecisionId),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProfileEvidence {
    pub id: EventId,
    pub source: ProfileEvidenceSource,
    pub text: String,
    pub at: Timestamp,
}

/// Revision changes on every mutation, including evidence and the learning control.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UserProfileSnapshot {
    pub text: String,
    pub previous_text: Option<String>,
    pub evidence: Vec<ProfileEvidence>,
    pub learning_enabled: bool,
    /// New retained answers and overrides since the latest rewrite or edit.
    pub new_evidence_count: u64,
    /// A Forget cleared the prose and needs a rewrite as soon as learning resumes.
    pub forget_rebuild_required: bool,
    /// Evidence changed since the last rewrite; stale text must not be used for decisions.
    pub rewrite_required: bool,
    pub revision: u64,
}
