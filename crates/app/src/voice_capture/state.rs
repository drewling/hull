use std::{ops::Range, time::Instant};

use hull_core::{VoiceCancellation, VoiceSessionId, VoiceTarget};

use crate::voice_controls::{DictateKeyPhase, VOICE_CANCELING_STATUS, VoiceControlState};

use super::MAX_RECORDING;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum VoiceState {
    #[default]
    Idle,
    Starting,
    CancellingStart,
    Recording {
        session: VoiceSessionId,
        started: Instant,
    },
    Transcribing {
        session: VoiceSessionId,
    },
    Draft,
    Failed,
}

impl VoiceState {
    pub(crate) const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Starting
                | Self::CancellingStart
                | Self::Recording { .. }
                | Self::Transcribing { .. }
        )
    }

    pub(crate) const fn control_state(self) -> VoiceControlState {
        match self {
            Self::Idle => VoiceControlState::Ready,
            Self::Starting => VoiceControlState::Starting,
            Self::CancellingStart => VoiceControlState::Cancelling,
            Self::Recording { .. } => VoiceControlState::Recording,
            Self::Transcribing { .. } => VoiceControlState::Transcribing,
            Self::Draft => VoiceControlState::Draft,
            Self::Failed => VoiceControlState::Failed,
        }
    }

    /// Control state and status line for the four live states. Hosts own Idle, Draft and Failed.
    pub(crate) fn live_presentation(
        self,
        holding: bool,
    ) -> Option<(VoiceControlState, Option<String>)> {
        let status = match self {
            Self::Starting => "Preparing microphone…".to_owned(),
            Self::CancellingStart => VOICE_CANCELING_STATUS.to_owned(),
            Self::Recording { started, .. } if holding => {
                let seconds = started.elapsed().as_secs().min(MAX_RECORDING.as_secs());
                let remaining = MAX_RECORDING.as_secs().saturating_sub(seconds);
                if remaining <= 5 {
                    format!("Listening. {remaining}s left")
                } else {
                    "Listening. Release to insert.".to_owned()
                }
            }
            Self::Recording { .. } => "Listening. Click to stop.".to_owned(),
            Self::Transcribing { .. } => "Transcribing…".to_owned(),
            Self::Idle | Self::Draft | Self::Failed => return None,
        };
        Some((self.control_state(), Some(status)))
    }
}

#[derive(Clone)]
pub(crate) struct VoiceContext {
    pub(crate) attempt: u64,
    pub(crate) target: VoiceTarget,
    pub(crate) cancellation: VoiceCancellation,
    pub(crate) selection: Range<usize>,
    pub(crate) previous_text: String,
}

#[derive(Default)]
pub(crate) struct VoiceCapture {
    pub(crate) state: VoiceState,
    pub(crate) context: Option<VoiceContext>,
    /// The most recent attempt started by this host.
    pub(crate) attempt: u64,
    /// Text before the transcript was inserted, for Discard.
    pub(crate) previous_text: Option<String>,
    /// Text right after insertion, to tell whether the user has edited it since.
    pub(crate) inserted_text: Option<String>,
    pub(crate) draft_edited: bool,
    /// Hold-to-talk key or button phase. `hold_generation` invalidates the pending timer.
    pub(crate) hold: DictateKeyPhase,
    pub(super) hold_generation: u64,
}

impl VoiceCapture {
    pub(crate) fn hold_pending(&self) -> bool {
        self.hold == DictateKeyPhase::Pending
    }

    pub(crate) fn hold_holding(&self) -> bool {
        self.hold == DictateKeyPhase::Holding
    }

    pub(super) fn set_hold_idle(&mut self) {
        self.hold = DictateKeyPhase::Idle;
        self.hold_generation = self.hold_generation.wrapping_add(1);
    }

    pub(super) fn is_current(&self, attempt: u64) -> bool {
        self.context
            .as_ref()
            .is_some_and(|context| context.attempt == attempt)
    }

    pub(crate) fn start_is_current(&self, attempt: u64) -> bool {
        self.is_current(attempt) && matches!(self.state, VoiceState::Starting)
    }

    pub(crate) fn transcription_is_current(&self, attempt: u64, session: VoiceSessionId) -> bool {
        self.is_current(attempt)
            && matches!(self.state, VoiceState::Transcribing { session: active } if active == session)
    }

    pub(crate) fn reset_draft(&mut self) {
        self.previous_text = None;
        self.inserted_text = None;
        self.draft_edited = false;
    }
}
