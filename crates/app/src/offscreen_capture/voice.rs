use crate::voice_controls::VoiceControlState;

pub(crate) struct VoicePreview {
    pub state: VoiceControlState,
    pub status: Option<String>,
}

impl VoicePreview {
    pub(crate) fn new(state: VoiceControlState, elapsed: u64) -> Self {
        let status = match state {
            VoiceControlState::Starting => "Preparing microphone…".to_owned(),
            VoiceControlState::Recording => {
                format!("Recording {}:{:02}", elapsed / 60, elapsed % 60)
            }
            VoiceControlState::Transcribing => "Transcribing…".to_owned(),
            _ => "Voice controls".to_owned(),
        };
        Self {
            state,
            status: Some(format!("SIMULATED · {status}")),
        }
    }
}
