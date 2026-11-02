use crate::{DecisionId, DecisionRevision, Generation, ProjectId, SeatId};
use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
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
    NewWork {
        project: ProjectId,
        seat: Option<SeatId>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    },
    Composer {
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    },
    DecisionAnswer {
        project: ProjectId,
        seat: Option<SeatId>,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
        decision: DecisionId,
        request_revision: DecisionRevision,
    },
}

impl VoiceTarget {
    #[must_use]
    pub const fn new_work(
        project: ProjectId,
        seat: Option<SeatId>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    ) -> Self {
        Self::NewWork {
            project,
            seat,
            target,
            draft_revision,
        }
    }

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
        seat: Option<SeatId>,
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
            Self::NewWork { target, .. }
            | Self::Composer { target, .. }
            | Self::DecisionAnswer { target, .. } => *target,
        }
    }

    #[must_use]
    pub const fn draft_revision(&self) -> DraftRevision {
        match self {
            Self::NewWork { draft_revision, .. }
            | Self::Composer { draft_revision, .. }
            | Self::DecisionAnswer { draft_revision, .. } => *draft_revision,
        }
    }

    #[must_use]
    pub const fn project(&self) -> ProjectId {
        match self {
            Self::NewWork { project, .. }
            | Self::Composer { project, .. }
            | Self::DecisionAnswer { project, .. } => *project,
        }
    }

    #[must_use]
    pub const fn seat(&self) -> Option<SeatId> {
        match self {
            Self::NewWork { seat, .. } | Self::DecisionAnswer { seat, .. } => *seat,
            Self::Composer { seat, .. } => Some(*seat),
        }
    }

    #[must_use]
    pub const fn generation(&self) -> Option<Generation> {
        match self {
            Self::Composer { generation, .. } | Self::DecisionAnswer { generation, .. } => {
                *generation
            }
            Self::NewWork { .. } => None,
        }
    }

    #[must_use]
    pub const fn decision(&self) -> Option<(DecisionId, DecisionRevision)> {
        match self {
            Self::NewWork { .. } | Self::Composer { .. } => None,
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
        /// True when capture automatically stopped at its selected duration limit.
        reached_duration_limit: bool,
    },
    Cancelled {
        session: VoiceSessionId,
    },
    Failed {
        session: VoiceSessionId,
        reason: VoiceFailure,
    },
}

/// PCM sample layout passed from an app-owned capture boundary to a transcriber.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PcmFormat {
    sample_rate_hz: u32,
    channels: u16,
}

impl PcmFormat {
    /// Creates a PCM format with a positive sample rate and channel count.
    ///
    /// # Errors
    ///
    /// Returns [`TranscribeError::UnsupportedFormat`] if either value is zero.
    pub fn new(sample_rate_hz: u32, channels: u16) -> Result<Self, TranscribeError> {
        if sample_rate_hz == 0 || channels == 0 {
            return Err(TranscribeError::UnsupportedFormat);
        }
        Ok(Self {
            sample_rate_hz,
            channels,
        })
    }

    #[must_use]
    pub const fn sample_rate_hz(self) -> u32 {
        self.sample_rate_hz
    }

    #[must_use]
    pub const fn channels(self) -> u16 {
        self.channels
    }
}

/// Interleaved signed 16-bit PCM with an enforced complete-frame boundary.
#[derive(Clone, Eq, PartialEq)]
pub struct PcmChunk {
    format: PcmFormat,
    samples: Vec<i16>,
    frames: u64,
}

impl PcmChunk {
    /// Creates a non-empty chunk whose sample count is divisible by channel count.
    ///
    /// # Errors
    ///
    /// Returns [`TranscribeError::InvalidAudio`] for empty or misaligned samples, or
    /// [`TranscribeError::LimitExceeded`] if the frame count cannot be represented.
    pub fn new(format: PcmFormat, samples: Vec<i16>) -> Result<Self, TranscribeError> {
        if samples.is_empty() || !samples.len().is_multiple_of(usize::from(format.channels)) {
            return Err(TranscribeError::InvalidAudio);
        }
        let frames = samples.len() / usize::from(format.channels);
        let frames = u64::try_from(frames).map_err(|_| TranscribeError::LimitExceeded)?;
        Ok(Self {
            format,
            samples,
            frames,
        })
    }

    #[must_use]
    pub const fn format(&self) -> PcmFormat {
        self.format
    }

    #[must_use]
    pub fn frames(&self) -> u64 {
        self.frames
    }

    #[must_use]
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }
}

impl fmt::Debug for PcmChunk {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PcmChunk([REDACTED])")
    }
}

/// Hard upper bounds applied to one transcription request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceLimits {
    audio_frames: u64,
    chunk_frames: u64,
    transcript_bytes: u64,
}

impl VoiceLimits {
    /// Creates positive limits with a chunk cap no greater than the total audio cap.
    ///
    /// # Errors
    ///
    /// Returns [`TranscribeError::LimitExceeded`] if any limit is zero or the chunk cap
    /// exceeds the total audio cap.
    pub fn new(
        max_audio_frames: u64,
        max_chunk_frames: u64,
        max_transcript_bytes: u64,
    ) -> Result<Self, TranscribeError> {
        if max_audio_frames == 0
            || max_chunk_frames == 0
            || max_transcript_bytes == 0
            || max_chunk_frames > max_audio_frames
        {
            return Err(TranscribeError::LimitExceeded);
        }
        Ok(Self {
            audio_frames: max_audio_frames,
            chunk_frames: max_chunk_frames,
            transcript_bytes: max_transcript_bytes,
        })
    }

    #[must_use]
    pub const fn max_audio_frames(self) -> u64 {
        self.audio_frames
    }

    #[must_use]
    pub const fn max_chunk_frames(self) -> u64 {
        self.chunk_frames
    }

    #[must_use]
    pub const fn max_transcript_bytes(self) -> u64 {
        self.transcript_bytes
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioDisclosure {
    LocalOnly,
    ExplicitCloudConsent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TranscriberKind {
    LocalParakeet,
    AppleSpeechAnalyzer,
    CloudRealtime,
    SamplePreview,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TranscribeError {
    #[error("transcriber is unavailable: {0:?}")]
    Unavailable(VoiceUnavailable),
    #[error("transcription was cancelled")]
    Cancelled,
    #[error("PCM format is unsupported")]
    UnsupportedFormat,
    #[error("voice request exceeded a configured limit")]
    LimitExceeded,
    #[error("transcription transport failed")]
    TransportFailed,
    #[error("transcription inference failed")]
    InferenceFailed,
    #[error("audio chunk is empty or malformed")]
    InvalidAudio,
    #[error("this transcriber requires explicit cloud consent")]
    ConsentRequired,
    #[error("transcription session is already closed")]
    ClosedSession,
}

/// Shared cancellation signal and atomic admission fence for microphone startup.
///
/// Dropping a clone does not cancel work. Capture startup is admitted at the atomic transition
/// immediately before the input stream is started. If cancellation wins before that transition,
/// the stream opener must not run. If startup admission wins first, cancellation is ordered after
/// startup began and the caller must promptly discard any resulting capture.
#[derive(Clone, Default)]
pub struct VoiceCancellation(Arc<AtomicU8>);

const VOICE_PENDING: u8 = 0;
const VOICE_CANCELLED: u8 = 1;
const VOICE_START_ADMITTED: u8 = 2;
const VOICE_CANCELLED_AFTER_ADMISSION: u8 = 3;

impl VoiceCancellation {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        loop {
            let state = self.0.load(Ordering::Acquire);
            let next = match state {
                VOICE_PENDING => VOICE_CANCELLED,
                VOICE_START_ADMITTED => VOICE_CANCELLED_AFTER_ADMISSION,
                _ => return,
            };
            if self
                .0
                .compare_exchange(state, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return;
            }
        }
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        matches!(
            self.0.load(Ordering::Acquire),
            VOICE_CANCELLED | VOICE_CANCELLED_AFTER_ADMISSION
        )
    }

    /// Atomically admits microphone startup unless cancellation has already won.
    #[must_use]
    pub fn try_admit_capture_start(&self) -> bool {
        self.0
            .compare_exchange(
                VOICE_PENDING,
                VOICE_START_ADMITTED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Reports whether startup admission won, including when cancellation came afterward.
    #[must_use]
    pub fn capture_start_was_admitted(&self) -> bool {
        matches!(
            self.0.load(Ordering::Acquire),
            VOICE_START_ADMITTED | VOICE_CANCELLED_AFTER_ADMISSION
        )
    }
}

impl fmt::Debug for VoiceCancellation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VoiceCancellation([REDACTED])")
    }
}

#[derive(Clone, Debug)]
pub struct TranscriptionRequest {
    session: VoiceSessionId,
    format: PcmFormat,
    limits: VoiceLimits,
    disclosure: AudioDisclosure,
    cancellation: VoiceCancellation,
}

impl TranscriptionRequest {
    #[must_use]
    pub const fn new(
        session: VoiceSessionId,
        format: PcmFormat,
        limits: VoiceLimits,
        disclosure: AudioDisclosure,
        cancellation: VoiceCancellation,
    ) -> Self {
        Self {
            session,
            format,
            limits,
            disclosure,
            cancellation,
        }
    }

    #[must_use]
    pub const fn session(&self) -> VoiceSessionId {
        self.session
    }

    #[must_use]
    pub const fn format(&self) -> PcmFormat {
        self.format
    }

    #[must_use]
    pub const fn limits(&self) -> VoiceLimits {
        self.limits
    }

    #[must_use]
    pub const fn disclosure(&self) -> AudioDisclosure {
        self.disclosure
    }

    #[must_use]
    pub const fn cancellation(&self) -> &VoiceCancellation {
        &self.cancellation
    }
}

pub type VoiceFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait Transcriber: Send + Sync {
    fn kind(&self) -> TranscriberKind;

    fn start(
        &self,
        request: TranscriptionRequest,
    ) -> VoiceFuture<'_, Result<Box<dyn TranscriptionSession>, TranscribeError>>;
}

pub trait TranscriptionSession: Send {
    fn push(&mut self, chunk: PcmChunk) -> VoiceFuture<'_, Result<(), TranscribeError>>;

    fn finish(&mut self) -> VoiceFuture<'_, Result<TranscriptText, TranscribeError>>;

    fn cancel(&mut self) -> VoiceFuture<'_, ()>;
}

#[cfg(test)]
mod tests {
    use super::VoiceTargetId;
    use super::{
        DraftRevision, InvalidTranscriptText, TranscriptText, VoiceCancellation, VoiceSession,
        VoiceTarget,
    };
    use crate::{DecisionId, DecisionRevision, Generation, ProjectId, SeatId};

    #[test]
    fn cancellation_and_capture_admission_have_one_atomic_winner() {
        let cancelled_first = VoiceCancellation::new();
        cancelled_first.cancel();
        assert!(!cancelled_first.try_admit_capture_start());
        assert!(cancelled_first.is_cancelled());
        assert!(!cancelled_first.capture_start_was_admitted());

        let admitted_first = VoiceCancellation::new();
        assert!(admitted_first.try_admit_capture_start());
        admitted_first.cancel();
        assert!(admitted_first.is_cancelled());
        assert!(admitted_first.capture_start_was_admitted());
        assert!(!admitted_first.try_admit_capture_start());
    }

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
            Some(SeatId::new()),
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
    fn decision_answer_target_can_pin_a_human_owned_input() {
        let target = VoiceTarget::decision_answer(
            ProjectId::new(),
            None,
            None,
            VoiceTargetId::new(),
            DraftRevision::new(0),
            DecisionId::new(),
            DecisionRevision::FIRST,
        );

        assert_eq!(target.seat(), None);
        assert_eq!(target.generation(), None);
        assert!(target.decision().is_some());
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
    fn new_work_target_pins_project_auto_or_seat_mode_and_draft_revision() {
        let project = ProjectId::new();
        let target_id = VoiceTargetId::new();
        let revision = DraftRevision::new(3);
        let auto = VoiceTarget::new_work(project, None, target_id, revision);
        let seat = SeatId::new();
        let assigned = VoiceTarget::new_work(project, Some(seat), target_id, revision);

        assert_eq!(auto.project(), project);
        assert_eq!(auto.seat(), None);
        assert_eq!(auto.target_id(), target_id);
        assert_eq!(auto.draft_revision(), revision);
        assert_eq!(auto.generation(), None);
        assert_eq!(auto.decision(), None);
        assert_ne!(auto, assigned);
        assert_ne!(
            auto,
            VoiceTarget::new_work(project, None, target_id, DraftRevision::new(4))
        );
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

    #[test]
    fn pcm_format_and_chunks_reject_invalid_alignment() {
        use super::{PcmChunk, PcmFormat, TranscribeError};

        let mono = PcmFormat::new(16_000, 1).unwrap();
        assert_eq!(mono.sample_rate_hz(), 16_000);
        assert_eq!(mono.channels(), 1);
        assert_eq!(PcmChunk::new(mono, vec![0_i16; 320]).unwrap().frames(), 320);

        let stereo = PcmFormat::new(16_000, 2).unwrap();
        assert_eq!(
            PcmChunk::new(stereo, vec![0_i16; 3]),
            Err(TranscribeError::InvalidAudio)
        );
        assert_eq!(
            PcmFormat::new(0, 1),
            Err(TranscribeError::UnsupportedFormat)
        );
    }

    #[test]
    fn voice_limits_require_positive_consistent_bounds() {
        use super::{TranscribeError, VoiceLimits};

        assert!(VoiceLimits::new(1_000, 320, 512).is_ok());
        assert_eq!(
            VoiceLimits::new(0, 1, 1),
            Err(TranscribeError::LimitExceeded)
        );
        assert_eq!(
            VoiceLimits::new(100, 101, 1),
            Err(TranscribeError::LimitExceeded)
        );
    }

    #[test]
    fn cancellation_is_idempotent_and_debug_does_not_expose_state() {
        use super::VoiceCancellation;

        let cancellation = VoiceCancellation::new();
        assert!(!cancellation.is_cancelled());
        cancellation.cancel();
        cancellation.cancel();
        assert!(cancellation.is_cancelled());
        assert_eq!(format!("{cancellation:?}"), "VoiceCancellation([REDACTED])");
    }
}
