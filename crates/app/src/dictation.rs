//! Push-to-talk dictation into one editor. A [`Dictation`] wraps gpui-component's `SpeechState`
//! (microphone capture and the session lifecycle, including its stale-session fence) with
//! Hull's rules: local Parakeet only, the transcript lands in the editor as ordinary editable
//! text at the cursor, Discard restores what was there, and nothing is ever sent or uploaded.
//!
//! The composer and the Inbox answer each own one.

use std::{
    ops::Range,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext as _, Context, Entity, KeyDownEvent, KeyUpEvent, Subscription, Task, Window,
};
use gpui_component::{
    input::TextareaState,
    speech::{SpeechError, SpeechEvent, SpeechState, SpeechStatus},
};

use crate::{
    keymap::{self, ActionId, KeymapState},
    runtime_data::RuntimeHostData,
    toast_stack::{Notice, ToastWindowExt as _},
    voice_controls::{
        DictateKeyPhase, HOLD_TO_TALK_THRESHOLD, MODEL_MISSING_MESSAGE, VoiceControlState,
    },
};

#[cfg(feature = "voice")]
mod parakeet;
#[cfg(all(windows, feature = "voice"))]
mod wave_import;
#[cfg(not(feature = "voice"))]
mod parakeet {
    use super::*;
    use std::path::Path;

    pub(super) fn speech_state(
        _root: Option<PathBuf>,
        _executor: tokio::runtime::Handle,
        cx: &mut Context<SpeechState>,
    ) -> SpeechState {
        SpeechState::new(cx).system_fallback(false)
    }

    pub(super) fn model_installed(_root: &Path) -> bool {
        false
    }
}

pub(crate) const MAX_RECORDING: Duration = Duration::from_secs(60);
const MODEL_POLL_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) fn hold_to_talk_enabled(cx: &App) -> bool {
    cx.try_global::<crate::voice_preferences::VoicePreferences>()
        .is_none_or(|preferences| preferences.hold_to_talk)
}

/// Text before and right after the transcript went in, so Discard can put it back.
struct Draft {
    before: String,
    inserted: String,
}

pub(crate) struct Dictation {
    #[cfg(feature = "offscreen-capture")]
    preview: Option<crate::offscreen_capture::voice::VoicePreview>,
    speech: Entity<SpeechState>,
    editor: Entity<TextareaState>,
    /// Selection and text when recording began; the transcript replaces that selection.
    pinned: Option<(Range<usize>, String)>,
    #[cfg(all(windows, feature = "voice"))]
    wave_import: Option<(tokio_util::sync::DropGuard, Task<()>)>,
    draft: Option<Draft>,
    hold: DictateKeyPhase,
    hold_chord: Option<gpui::Keystroke>,
    hold_task: Option<Task<()>>,
    started: Option<Instant>,
    recording_deadline: Option<Task<()>>,
    message: Option<String>,
    notice: Option<String>,
    model_missing: bool,
    model_confirmed_missing: bool,
    _subscriptions: [Subscription; 3],
}

impl Dictation {
    pub(crate) fn new(
        editor: Entity<TextareaState>,
        data: &RuntimeHostData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(feature = "offscreen-capture")]
        if let Some(scenario) = cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .copied()
            && let Some(state) = scenario.voice
        {
            let speech = cx.new(|cx| SpeechState::new(cx).system_fallback(false));
            if scenario.voice_recording_draft
                && data
                    .data_dir()
                    .is_some_and(crate::offscreen_capture::is_marked_scratch)
            {
                editor.update(cx, |editor, cx| {
                    editor.replace_all("Keep this unsent draft".to_owned(), window, cx);
                });
            }
            let mut dictation = Self::with_speech(editor, speech.clone(), window, cx);
            dictation.preview = Some(crate::offscreen_capture::voice::VoicePreview::new(
                state,
                scenario.voice_elapsed_seconds,
            ));
            if scenario.voice_permission_denied
                && data
                    .data_dir()
                    .is_some_and(crate::offscreen_capture::is_marked_scratch)
            {
                dictation.on_speech_event(
                    &speech,
                    &SpeechEvent::Error(SpeechError::PermissionDenied),
                    window,
                    cx,
                );
            }
            return dictation;
        }
        let root = data.data_dir().map(|dir| dir.join("artifacts"));
        let executor = data.executor();
        let model_missing = root
            .as_deref()
            .is_none_or(|root| !parakeet::model_installed(root));
        let speech = cx.new(|cx| parakeet::speech_state(root.clone(), executor, cx));
        let mut dictation = Self::with_speech(editor, speech, window, cx);
        dictation.model_missing = model_missing;
        #[cfg(feature = "voice")]
        {
            dictation.model_confirmed_missing = model_missing
                && root.as_deref().is_some_and(|root| {
                    matches!(
                        hull_voice::model_state(root),
                        None | Some(hull_voice::ModelState::IncompleteManaged)
                    )
                });
        }
        if let Some(root) = root.filter(|_| model_missing) {
            dictation.watch_for_model(root, cx);
        }
        dictation
    }

    fn with_speech(
        editor: Entity<TextareaState>,
        speech: Entity<SpeechState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = cx.subscribe_in(&speech, window, Self::on_speech_event);
        let progress = cx.observe(&speech, |_, _, cx| cx.notify());
        let blur = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.release_hold(cx);
            }
        });
        Self {
            #[cfg(feature = "offscreen-capture")]
            preview: None,
            speech,
            editor,
            pinned: None,
            #[cfg(all(windows, feature = "voice"))]
            wave_import: None,
            draft: None,
            hold: DictateKeyPhase::Idle,
            hold_chord: None,
            hold_task: None,
            started: None,
            recording_deadline: None,
            message: None,
            notice: None,
            model_missing: false,
            model_confirmed_missing: false,
            _subscriptions: [events, progress, blur],
        }
    }

    /// The user installs the model in Terminal while Hull is open, so look again until it is there.
    fn watch_for_model(&self, root: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MODEL_POLL_INTERVAL).await;
                let present = parakeet::model_installed(&root);
                #[cfg(feature = "voice")]
                let confirmed_missing = matches!(
                    hull_voice::model_state(&root),
                    None | Some(hull_voice::ModelState::IncompleteManaged)
                );
                #[cfg(not(feature = "voice"))]
                let confirmed_missing = false;
                let waiting = this
                    .update(cx, |this, cx| {
                        if this.model_confirmed_missing != (!present && confirmed_missing) {
                            this.model_confirmed_missing = !present && confirmed_missing;
                            cx.notify();
                        }
                        if present {
                            this.model_missing = false;
                            this.model_confirmed_missing = false;
                            if this.message.as_deref() == Some(MODEL_MISSING_MESSAGE) {
                                this.message = None;
                            }
                            cx.notify();
                        }
                        !present
                    })
                    .unwrap_or(false);
                if !waiting {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn is_active(&self, cx: &App) -> bool {
        #[cfg(all(windows, feature = "voice"))]
        if self.wave_import.is_some() {
            return true;
        }
        self.speech.read(cx).status().is_active()
    }

    pub(crate) fn hold_pending(&self) -> bool {
        self.hold == DictateKeyPhase::Pending
    }

    pub(crate) fn model_missing(&self) -> bool {
        self.model_missing
    }

    pub(crate) fn model_confirmed_missing(&self) -> bool {
        self.model_confirmed_missing
    }

    pub(crate) fn clear_message(&mut self, cx: &mut Context<Self>) {
        if self.message.take().is_some() {
            cx.notify();
        }
    }

    /// A failure to show, such as a missing model or an unavailable microphone.
    pub(crate) fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    fn live_draft(&self, cx: &App) -> Option<&Draft> {
        self.draft
            .as_ref()
            .filter(|_| !self.editor.read(cx).value().is_empty())
    }

    pub(crate) fn control_state(&self, cx: &App) -> VoiceControlState {
        #[cfg(all(windows, feature = "voice"))]
        if self.wave_import.is_some() {
            return VoiceControlState::Transcribing;
        }
        #[cfg(feature = "offscreen-capture")]
        if let Some(preview) = &self.preview {
            return preview.state;
        }
        let speech = self.speech.read(cx);
        if !speech.has_recognizer() {
            return VoiceControlState::Hidden;
        }
        match speech.status() {
            SpeechStatus::Connecting => VoiceControlState::Starting,
            SpeechStatus::Recording => VoiceControlState::Recording,
            SpeechStatus::Stopping => VoiceControlState::Transcribing,
            SpeechStatus::Idle => match self.live_draft(cx) {
                Some(draft) if self.editor.read(cx).value().as_str() != draft.inserted => {
                    VoiceControlState::DraftEdited
                }
                Some(_) => VoiceControlState::Draft,
                None => VoiceControlState::Ready,
            },
        }
    }

    pub(crate) fn status_line(&self, cx: &App) -> Option<String> {
        #[cfg(feature = "offscreen-capture")]
        if let Some(preview) = &self.preview {
            return preview.status.clone();
        }
        match self.control_state(cx) {
            VoiceControlState::Starting => Some("Preparing microphone…".to_owned()),
            VoiceControlState::Recording => {
                let seconds = self
                    .started
                    .map_or(0, |started| started.elapsed().as_secs());
                let remaining = MAX_RECORDING.as_secs().saturating_sub(seconds);
                Some(if remaining <= 5 {
                    format!("Listening. {remaining}s left")
                } else if self.hold == DictateKeyPhase::Holding {
                    "Listening. Release to insert.".to_owned()
                } else {
                    "Listening. Click to stop.".to_owned()
                })
            }
            VoiceControlState::Transcribing => Some("Transcribing…".to_owned()),
            VoiceControlState::Draft => {
                Some("Voice draft · editable. Send remains a separate action.".to_owned())
            }
            VoiceControlState::DraftEdited => Some(
                "Edited transcript text will be kept. Send remains a separate action.".to_owned(),
            ),
            VoiceControlState::Hidden | VoiceControlState::Ready => None,
        }
    }

    pub(crate) fn begin(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "offscreen-capture")]
        if self.preview.is_some() {
            return;
        }
        if self.control_state(cx) != VoiceControlState::Ready {
            return;
        }
        if self.model_missing {
            self.message = Some(MODEL_MISSING_MESSAGE.to_owned());
            cx.notify();
            return;
        }
        let editor = self.editor.read(cx);
        self.pinned = Some((editor.selected_range(), editor.value().to_string()));
        self.message = None;
        self.notice = None;
        self.speech.update(cx, |speech, cx| speech.start(cx));
        cx.notify();
    }

    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        self.recording_deadline = None;
        self.set_hold_idle();
        self.speech.update(cx, |speech, cx| speech.stop(cx));
    }

    /// Ends whatever is in flight and forgets the draft. Also used when the target changes.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.recording_deadline = None;
        self.set_hold_idle();
        #[cfg(all(windows, feature = "voice"))]
        let _ = self.wave_import.take();
        self.pinned = None;
        self.draft = None;
        self.message = None;
        self.speech.update(cx, |speech, cx| speech.cancel(cx));
        cx.notify();
    }

    /// Typing during a recording would be overwritten by the transcript, so it ends the recording.
    pub(crate) fn editor_changed(&mut self, cx: &mut Context<Self>) {
        if self.is_active(cx) {
            self.cancel(cx);
        }
    }

    /// Restores the pre-dictation text, unless the user has edited the transcript since.
    pub(crate) fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        if self.editor.read(cx).value().as_str() == draft.inserted {
            self.editor.update(cx, |editor, cx| {
                editor.replace_all(draft.before, window, cx)
            });
        }
        cx.notify();
    }

    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.control_state(cx) {
            VoiceControlState::Ready => self.begin(cx),
            VoiceControlState::Starting => self.cancel(cx),
            VoiceControlState::Recording => self.stop(cx),
            _ => {}
        }
    }

    /// The Dictate shortcut, and Escape while dictating. Returns whether the key was used.
    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.control_state(cx) == VoiceControlState::Hidden {
            return false;
        }
        let dictate = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::Dictate, state));
        if dictate {
            if !event.is_held {
                if hold_to_talk_enabled(cx) {
                    if self.hold == DictateKeyPhase::Idle {
                        self.hold_press(cx);
                        if self.hold != DictateKeyPhase::Idle {
                            self.hold_chord = Some(event.keystroke.clone());
                        }
                    }
                } else {
                    self.toggle(cx);
                }
            }
            return true;
        }
        if event.is_held || !event.keystroke.key.eq_ignore_ascii_case("escape") {
            return false;
        }
        if self.hold_pending() {
            self.set_hold_idle();
            return true;
        }
        match self.control_state(cx) {
            VoiceControlState::Starting => self.cancel(cx),
            VoiceControlState::Recording | VoiceControlState::Transcribing => {
                self.cancel(cx);
                #[cfg(feature = "offscreen-capture")]
                if let Some(preview) = &mut self.preview {
                    preview.state = VoiceControlState::Ready;
                    preview.status = None;
                }
                struct DictationDiscarded;
                window.push_toast(
                    Notice::default()
                        .id::<DictationDiscarded>()
                        .message("Dictation discarded"),
                    cx,
                );
            }
            _ => return false,
        }
        true
    }

    /// The Dictate key came up. A short press toggles and a long press stops.
    pub(crate) fn key_up(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) -> bool {
        if !self
            .hold_chord
            .as_ref()
            .is_some_and(|chord| chord.key.eq_ignore_ascii_case(&event.keystroke.key))
        {
            return false;
        }
        self.set_hold_idle();
        self.toggle(cx);
        true
    }

    /// macOS sends modifier releases as flags changes rather than key-up events.
    pub(crate) fn modifiers_changed(&mut self, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        let Some(chord) = &self.hold_chord else {
            return;
        };
        let held = chord.modifiers;
        if (held.control && !modifiers.control)
            || (held.alt && !modifiers.alt)
            || (held.shift && !modifiers.shift)
            || (held.platform && !modifiers.platform)
            || (held.function && !modifiers.function)
        {
            self.set_hold_idle();
            self.toggle(cx);
        }
    }

    /// Starts the hold-to-talk timer. Recording begins if the key or button is still down after it.
    pub(crate) fn hold_press(&mut self, cx: &mut Context<Self>) {
        if !hold_to_talk_enabled(cx) || self.hold != DictateKeyPhase::Idle {
            return;
        }
        self.hold = DictateKeyPhase::Pending;
        self.hold_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD_TO_TALK_THRESHOLD).await;
            // The view may have closed before the hold timer elapsed.
            this.update(cx, |this, cx| {
                if this.hold == DictateKeyPhase::Pending {
                    this.hold = DictateKeyPhase::Holding;
                    this.begin(cx);
                }
            })
            .ok();
        }));
    }

    /// The mic button came up. A short press is a click, which records on its own.
    pub(crate) fn hold_button_release(&mut self, cx: &mut Context<Self>) {
        match self.hold {
            DictateKeyPhase::Idle => {}
            DictateKeyPhase::Pending => self.set_hold_idle(),
            DictateKeyPhase::Holding => {
                self.set_hold_idle();
                self.toggle(cx);
            }
        }
    }

    /// The window lost focus: a held key will never report its release.
    fn release_hold(&mut self, cx: &mut Context<Self>) {
        let was_holding = self.hold == DictateKeyPhase::Holding;
        self.set_hold_idle();
        if was_holding {
            self.toggle(cx);
        }
    }

    fn set_hold_idle(&mut self) {
        self.hold = DictateKeyPhase::Idle;
        self.hold_chord = None;
        self.hold_task = None;
    }

    /// Start the deadline independently of microphone callbacks, which can stall.
    fn start_recording_deadline(&mut self, cx: &mut Context<Self>) {
        let started = Instant::now();
        self.started = Some(started);
        let timer = cx.background_executor().timer(MAX_RECORDING);
        self.recording_deadline = Some(cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |this, cx| {
                if this.started == Some(started) && this.speech.read(cx).status().is_capturing() {
                    this.notice = Some(format!(
                        "Stopped at {} seconds. Dictate again to continue.",
                        MAX_RECORDING.as_secs()
                    ));
                    this.stop(cx);
                }
            })
            .ok();
        }));
    }

    fn on_speech_event(
        &mut self,
        _: &Entity<SpeechState>,
        event: &SpeechEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SpeechEvent::Started => self.start_recording_deadline(cx),
            SpeechEvent::Partial(_) => {}
            SpeechEvent::Final(text) => self.insert(text.trim(), window, cx),
            SpeechEvent::Cancelled => self.pinned = None,
            SpeechEvent::Error(error) => {
                self.pinned = None;
                self.message = Some(error_message(error));
            }
        }
        self.set_hold_idle_if_ended(cx);
        cx.notify();
    }

    fn set_hold_idle_if_ended(&mut self, cx: &App) {
        if !self.speech.read(cx).status().is_capturing() {
            self.recording_deadline = None;
            self.hold = DictateKeyPhase::Idle;
            self.hold_chord = None;
        }
    }

    fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((selection, before)) = self.pinned.take() else {
            return;
        };
        if text.is_empty() {
            self.message =
                Some("No speech was recognised. Your text is unchanged. Try again.".to_owned());
            return;
        }
        let Some((replacement, cursor)) = replace_at_selection(&before, selection, text) else {
            self.message = Some(
                "The selection changed. The transcript was not inserted. Record again.".to_owned(),
            );
            return;
        };
        self.draft = Some(Draft {
            before,
            inserted: replacement.clone(),
        });
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(replacement, window, cx);
            editor.set_selected_range(cursor..cursor, cx);
        });
    }
}

fn error_message(error: &SpeechError) -> String {
    match error {
        #[cfg(windows)]
        SpeechError::PermissionDenied => {
            "Check Windows microphone privacy settings.".to_owned()
        }
        #[cfg(not(windows))]
        SpeechError::PermissionDenied => {
            "Microphone access is off for Hull. Allow access in System Settings, then try again."
                .to_owned()
        }
        SpeechError::NoInputDevice => {
            "No microphone is available. Connect or select an input device, then try again."
                .to_owned()
        }
        SpeechError::Input(_) => {
            "Could not start the microphone. Check your input device and try again.".to_owned()
        }
        #[cfg(feature = "voice")]
        SpeechError::Recognizer(error)
            if matches!(error.downcast_ref::<hull_voice::VoiceError>(), Some(hull_voice::VoiceError::ModelInvalid)) =>
        {
            "Hull couldn’t load the local voice model. Your text is unchanged. Check Settings > Voice, then try again."
                .to_owned()
        }
        SpeechError::Recognizer(_) | SpeechError::Unsupported => {
            "Voice capture or local transcription failed. Your text is unchanged. Try again."
                .to_owned()
        }
    }
}

pub(crate) fn replace_at_selection(
    previous: &str,
    selection: Range<usize>,
    transcript: &str,
) -> Option<(String, usize)> {
    if selection.start > selection.end
        || selection.end > previous.len()
        || !previous.is_char_boundary(selection.start)
        || !previous.is_char_boundary(selection.end)
    {
        return None;
    }
    let cursor = selection.start + transcript.len();
    let mut replacement = previous.to_owned();
    replacement.replace_range(selection, transcript);
    Some((replacement, cursor))
}

#[cfg(test)]
pub(crate) mod tests;
