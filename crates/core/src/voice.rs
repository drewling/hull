use crate::{DecisionId, DecisionRevision, Generation, ProjectId, SeatId};
use std::fmt;
use uuid::Uuid;

macro_rules! voice_id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(Uuid);

        impl $name {
            #[allow(clippy::new_without_default)]
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            #[must_use]
            pub const fn from_uuid(value: Uuid) -> Self {
                Self(value)
            }

            #[must_use]
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }
    };
}

voice_id!(VoiceSessionId);
voice_id!(VoiceTargetId);

/// Revision of the editable text in a voice destination.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DraftRevision(u64);

impl DraftRevision {
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }
}

/// Immutable app-owned identity and context for one draft destination.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum VoiceTarget {
    Composer {
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    },
    DecisionAnswer {
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
        decision: DecisionId,
        request_revision: DecisionRevision,
    },
}

impl VoiceTarget {
    #[must_use]
    pub const fn composer(
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    ) -> Self {
        Self::Composer {
            project,
            seat,
            generation,
            target,
            draft_revision,
        }
    }

    #[must_use]
    pub const fn decision_answer(
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
        decision: DecisionId,
        request_revision: DecisionRevision,
    ) -> Self {
        Self::DecisionAnswer {
            project,
            seat,
            generation,
            target,
            draft_revision,
            decision,
            request_revision,
        }
    }

    #[must_use]
    pub const fn target_id(&self) -> VoiceTargetId {
        match self {
            Self::Composer { target, .. } | Self::DecisionAnswer { target, .. } => *target,
        }
    }

    #[must_use]
    pub const fn draft_revision(&self) -> DraftRevision {
        match self {
            Self::Composer { draft_revision, .. } | Self::DecisionAnswer { draft_revision, .. } => {
                *draft_revision
            }
        }
    }

    #[must_use]
    pub const fn project(&self) -> ProjectId {
        match self {
            Self::Composer { project, .. } | Self::DecisionAnswer { project, .. } => *project,
        }
    }

    #[must_use]
    pub const fn seat(&self) -> SeatId {
        match self {
            Self::Composer { seat, .. } | Self::DecisionAnswer { seat, .. } => *seat,
        }
    }

    #[must_use]
    pub const fn generation(&self) -> Option<Generation> {
        match self {
            Self::Composer { generation, .. } | Self::DecisionAnswer { generation, .. } => {
                *generation
            }
        }
    }

    #[must_use]
    pub const fn decision(&self) -> Option<(DecisionId, DecisionRevision)> {
        match self {
            Self::Composer { .. } => None,
            Self::DecisionAnswer {
                decision,
                request_revision,
                ..
            } => Some((*decision, *request_revision)),
        }
    }
}

/// A process-local voice session pinned to one immutable destination.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoiceSession {
    id: VoiceSessionId,
    target: VoiceTarget,
}

impl VoiceSession {
    #[must_use]
    pub fn new(target: VoiceTarget) -> Self {
        Self {
            id: VoiceSessionId::new(),
            target,
        }
    }

    #[must_use]
    pub const fn id(&self) -> VoiceSessionId {
        self.id
    }

    #[must_use]
    pub const fn target(&self) -> &VoiceTarget {
        &self.target
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceUnavailable {
    PermissionRequired,
    PermissionDenied,
    NoInputDevice,
    ModelMissing,
    ModelInvalid,
    EngineUnavailable,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceFailure {
    DeviceDisconnected,
    CaptureFailed,
    LimitExceeded,
    TranscriptionFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceCapability {
    Ready,
    Unavailable(VoiceUnavailable),
}

#[derive(Clone, Eq, PartialEq)]
pub struct TranscriptText(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidTranscriptText {
    #[error("transcript text must not be empty")]
    Empty,
    #[error("transcript text exceeds its byte limit")]
    TooLong,
    #[error("transcript byte limit cannot be represented on this platform")]
    LimitUnrepresentable,
}

impl TranscriptText {
    /// Creates non-empty transcript text bounded by the current session limit.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidTranscriptText::Empty`] for empty text or
    /// [`InvalidTranscriptText::TooLong`] when the UTF-8 byte length exceeds `max_bytes`.
    pub fn new(value: impl Into<String>, max_bytes: u64) -> Result<Self, InvalidTranscriptText> {
        let value = value.into();
        if value.is_empty() {
            return Err(InvalidTranscriptText::Empty);
        }
        let max_bytes =
            usize::try_from(max_bytes).map_err(|_| InvalidTranscriptText::LimitUnrepresentable)?;
        if value.len() > max_bytes {
            return Err(InvalidTranscriptText::TooLong);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TranscriptText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TranscriptText([REDACTED])")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VoiceUpdate {
    Recording {
        session: VoiceSessionId,
    },
    Transcribing {
        session: VoiceSessionId,
    },
    Partial {
        session: VoiceSessionId,
        text: TranscriptText,
    },
    Draft {
        session: VoiceSessionId,
        target: VoiceTarget,
        text: TranscriptText,
    },
    Cancelled {
        session: VoiceSessionId,
    },
    Failed {
        session: VoiceSessionId,
        reason: VoiceFailure,
    },
}

#[cfg(test)]
mod tests {
    use super::VoiceTargetId;
    use super::{DraftRevision, InvalidTranscriptText, TranscriptText, VoiceSession, VoiceTarget};
    use crate::{DecisionId, DecisionRevision, Generation, ProjectId, SeatId};

    #[test]
    fn draft_revision_accepts_zero_and_increment_is_checked() {
        assert_eq!(DraftRevision::new(0).get(), 0);
        assert_eq!(DraftRevision::new(u64::MAX).next(), None);
        assert_eq!(DraftRevision::new(8).next(), Some(DraftRevision::new(9)));
    }

    #[test]
    fn voice_target_keeps_exact_decision_and_field_pins() {
        let decision = DecisionId::new();
        let target = VoiceTarget::decision_answer(
            ProjectId::new(),
            SeatId::new(),
            Some(Generation::FIRST),
            VoiceTargetId::new(),
            DraftRevision::new(4),
            decision,
            DecisionRevision::FIRST,
        );
        let session = VoiceSession::new(target.clone());

        assert_eq!(session.target(), &target);
        assert_eq!(target.draft_revision().get(), 4);
        assert_eq!(target.decision(), Some((decision, DecisionRevision::FIRST)));
        assert_eq!(target.generation(), Some(Generation::FIRST));
        assert_ne!(session.id(), VoiceSession::new(target).id());
        assert_eq!(session.id().as_uuid().get_version_num(), 7);
    }

    #[test]
    fn composer_target_preserves_explicit_unoccupied_generation() {
        let target = VoiceTarget::composer(
            ProjectId::new(),
            SeatId::new(),
            None,
            VoiceTargetId::new(),
            DraftRevision::new(0),
        );

        assert!(target.generation().is_none());
        assert!(target.decision().is_none());
    }

    #[test]
    fn transcript_text_enforces_nonempty_byte_bound_and_redacts_debug() {
        assert_eq!(
            TranscriptText::new("", 5),
            Err(InvalidTranscriptText::Empty)
        );
        assert_eq!(
            TranscriptText::new("hello!", 5),
            Err(InvalidTranscriptText::TooLong)
        );
        let text = TranscriptText::new("private transcript", 32).unwrap();
        assert_eq!(text.as_str(), "private transcript");
        assert_eq!(format!("{text:?}"), "TranscriptText([REDACTED])");
    }

    #[test]
    fn transcript_text_counts_utf8_bytes_at_the_exact_boundary() {
        assert_eq!(TranscriptText::new("é", 2).unwrap().as_str(), "é");
        assert_eq!(
            TranscriptText::new("éa", 2),
            Err(InvalidTranscriptText::TooLong)
        );
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn transcript_text_rejects_unrepresentable_byte_limit() {
        assert_eq!(
            TranscriptText::new("x", u64::MAX),
            Err(InvalidTranscriptText::LimitUnrepresentable)
        );
    }

    #[test]
    fn transcript_debug_redaction_propagates_through_updates() {
        let update = super::VoiceUpdate::Partial {
            session: crate::VoiceSessionId::new(),
            text: TranscriptText::new("do not leak this", 32).unwrap(),
        };
        let debug = format!("{update:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("do not leak this"));
    }
}
