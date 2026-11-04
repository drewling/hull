use std::time::Duration;

use gpui::{AnyWindowHandle, Context};
use gpui_component::input::TextareaState;
use hull_core::{DraftRevision, VoiceTarget};

use super::SeatView;
use crate::{
    shell::runtime_data::{RuntimeProjectData, VoiceTaskError},
    voice_capture::{VoiceCapture, VoiceHost, VoiceState},
    voice_controls::{DictateKeyPhase, VoiceControlState},
};

const MODEL_AVAILABILITY_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const MODEL_MISSING_MESSAGE: &str = crate::voice_controls::MODEL_MISSING_MESSAGE;
pub(super) const MODEL_MISSING_TOOLTIP: &str = crate::voice_controls::MODEL_MISSING_TOOLTIP;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum VoiceModelAvailability {
    #[default]
    Available,
    Missing,
}

impl VoiceModelAvailability {
    pub(super) const fn is_missing(self) -> bool {
        matches!(self, Self::Missing)
    }
}

impl VoiceHost for SeatView {
    const VOICE_DRAFT: &'static str = "typed text";
    const VOICE_NOUN: &'static str = "composer";

    fn voice(&self) -> &VoiceCapture {
        &self.voice
    }
    fn voice_mut(&mut self) -> &mut VoiceCapture {
        &mut self.voice
    }
    fn voice_data(&self) -> &RuntimeProjectData {
        &self.data
    }
    fn voice_window(&self) -> AnyWindowHandle {
        self.window_handle
    }
    fn voice_editor(&self) -> &gpui::Entity<TextareaState> {
        &self.editor
    }

    fn prepare_voice(&mut self, cx: &mut Context<Self>) -> Option<VoiceTarget> {
        if !crate::voice_controls::voice_record_enabled(self.voice_model_availability.is_missing())
        {
            self.composer_error = Some(MODEL_MISSING_MESSAGE.to_owned());
            cx.notify();
            return None;
        }
        self.composer_notice = None;
        Some(VoiceTarget::composer(
            self.target.project,
            self.target.seat,
            None,
            self.voice_target_id,
            DraftRevision::new(self.voice_revision),
        ))
    }

    fn voice_target_matches(&self, target: &VoiceTarget) -> bool {
        target.project() == self.target.project
            && target.seat() == Some(self.target.seat)
            && target.target_id() == self.voice_target_id
            && target.draft_revision() == DraftRevision::new(self.voice_revision)
    }

    fn set_voice_message(&mut self, message: Option<String>) {
        self.composer_error = message;
    }

    fn voice_inserted(&mut self, _text: &str, reached_limit: bool, _cx: &mut Context<Self>) {
        if reached_limit {
            self.composer_notice = Some(crate::voice_controls::duration_limit_notice());
        }
    }

    fn voice_stopped(&mut self) {
        self.dictate_key_phase = DictateKeyPhase::Idle;
    }

    fn voice_cancelled(&mut self) {}

    fn voice_failed(&mut self, error: &VoiceTaskError, cx: &mut Context<Self>) {
        let model_missing = matches!(
            error,
            VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelMissing)
        );
        let start_watch = model_missing && !self.voice_model_availability.is_missing();
        self.voice_model_availability = if model_missing {
            VoiceModelAvailability::Missing
        } else {
            VoiceModelAvailability::Available
        };
        self.composer_error = Some(crate::voice_controls::voice_error_message(
            error,
            Self::VOICE_DRAFT,
        ));
        if start_watch {
            self.watch_for_voice_model(cx);
        }
    }
}

impl SeatView {
    pub(super) fn voice_presentation(
        &self,
        cx: &Context<Self>,
    ) -> (VoiceControlState, Option<String>) {
        let holding = self.dictate_key_phase == DictateKeyPhase::Holding;
        if let Some(live) = self.voice.state.live_presentation(holding) {
            return live;
        }
        match self.voice.state {
            VoiceState::Draft => {
                let edited = self
                    .voice
                    .inserted_text
                    .as_ref()
                    .is_some_and(|inserted| self.editor.read(cx).value().as_str() != inserted);
                (
                    if edited {
                        VoiceControlState::DraftEdited
                    } else {
                        VoiceControlState::Draft
                    },
                    Some(if edited {
                        "Edited transcript text will be kept. Send remains a separate action."
                            .to_owned()
                    } else {
                        "Voice draft · editable. Send remains a separate action.".to_owned()
                    }),
                )
            }
            VoiceState::Failed => (VoiceControlState::Failed, None),
            _ => (VoiceControlState::Ready, None),
        }
    }

    fn watch_for_voice_model(&self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(MODEL_AVAILABILITY_POLL_INTERVAL)
                    .await;
                let assets_present = data.voice_model_assets_present().await.unwrap_or(false);
                let still_waiting = this
                    .update(cx, |this, cx| {
                        if !this.voice_model_availability.is_missing() {
                            return false;
                        }
                        if assets_present {
                            this.voice_model_availability = VoiceModelAvailability::Available;
                            if this.composer_error.as_deref() == Some(MODEL_MISSING_MESSAGE) {
                                this.composer_error = None;
                            }
                            cx.notify();
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !still_waiting {
                    break;
                }
            }
        })
        .detach();
    }
}
