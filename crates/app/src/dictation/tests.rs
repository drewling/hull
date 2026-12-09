use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, Subscription, TestAppContext,
    Window, div,
};
use gpui_component::{
    input::TextareaState,
    speech::{
        AudioFormat, AudioInput, AudioSink, RecognitionSession, SpeechError, SpeechRecognizer,
        SpeechSink, SpeechState,
    },
};

use super::{Dictation, replace_at_selection};

mod key_release;
mod missing_model;
use crate::voice_controls::VoiceControlState;

/// Recognizes any recording as "fix".
struct FakeRecognizer;
struct FakeSession(SpeechSink);

impl SpeechRecognizer for FakeRecognizer {
    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        sink.ready(cx);
        Ok(Box::new(FakeSession(sink)))
    }
}

impl RecognitionSession for FakeSession {
    fn push_audio(&mut self, _: &[i16], _: &mut App) {}

    fn finish(&mut self, cx: &mut App) {
        self.0.phrase("fix", cx);
        self.0.finish(cx);
    }
}

#[derive(Clone, Default)]
pub(crate) struct FakeMicrophone {
    pub(crate) capturing: Rc<RefCell<bool>>,
}

impl AudioInput for FakeMicrophone {
    fn start(
        &self,
        _: AudioFormat,
        _: AudioSink,
        _: &mut App,
    ) -> Result<Subscription, SpeechError> {
        *self.capturing.borrow_mut() = true;
        let capturing = self.capturing.clone();
        Ok(Subscription::new(move || *capturing.borrow_mut() = false))
    }
}

struct Harness {
    dictation: Entity<Dictation>,
    editor: Entity<TextareaState>,
    microphone: FakeMicrophone,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn harness(test_cx: &mut TestAppContext) -> (Entity<Harness>, &mut gpui::VisualTestContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let (dictation, microphone) = recording_fixture(editor.clone(), window, cx);
        Harness {
            dictation,
            editor,
            microphone,
        }
    })
}

pub(crate) fn recording_fixture(
    editor: Entity<TextareaState>,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<Dictation>, FakeMicrophone) {
    let microphone = FakeMicrophone::default();
    let speech = cx.new(|cx| {
        SpeechState::new(cx)
            .system_fallback(false)
            .recognizer(FakeRecognizer)
            .input(microphone.clone())
    });
    let dictation = cx.new(|cx| Dictation::with_speech(editor, speech, window, cx));
    (dictation, microphone)
}

fn type_text(harness: &Entity<Harness>, text: &str, cx: &mut gpui::VisualTestContext) {
    cx.update(|window, cx| {
        let editor = harness.read(cx).editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_value(text.to_owned(), window, cx);
            editor.set_selected_range(text.len()..text.len(), cx);
        });
    });
}

fn state(harness: &Entity<Harness>, cx: &mut gpui::VisualTestContext) -> VoiceControlState {
    cx.update(|_, cx| {
        let dictation = harness.read(cx).dictation.clone();
        dictation.read(cx).control_state(cx)
    })
}

fn act(
    harness: &Entity<Harness>,
    cx: &mut gpui::VisualTestContext,
    act: impl FnOnce(&mut Dictation, &mut Window, &mut Context<Dictation>),
) {
    cx.update(|window, cx| {
        let dictation = harness.read(cx).dictation.clone();
        dictation.update(cx, |dictation, cx| act(dictation, window, cx));
    });
    cx.run_until_parked();
}

fn text(harness: &Entity<Harness>, cx: &mut gpui::VisualTestContext) -> String {
    cx.update(|_, cx| harness.read(cx).editor.read(cx).value().to_string())
}

#[gpui::test]
fn released_hold_does_not_start_recording_during_a_new_press(test_cx: &mut TestAppContext) {
    let clock = test_cx.executor();
    let (harness, cx) = harness(test_cx);
    act(&harness, cx, |dictation, _, cx| dictation.hold_press(cx));
    clock.advance_clock(std::time::Duration::from_millis(150));
    act(&harness, cx, |dictation, _, cx| {
        dictation.hold_button_release(cx)
    });
    act(&harness, cx, |dictation, _, cx| dictation.hold_press(cx));
    clock.advance_clock(std::time::Duration::from_millis(100));
    assert!(!harness.read_with(cx, |harness, _| *harness.microphone.capturing.borrow()));
    clock.advance_clock(std::time::Duration::from_millis(150));
    assert!(harness.read_with(cx, |harness, _| *harness.microphone.capturing.borrow()));
    act(&harness, cx, |dictation, _, cx| {
        dictation.hold_button_release(cx)
    });
    assert!(!harness.read_with(cx, |harness, _| *harness.microphone.capturing.borrow()));
}

#[gpui::test]
fn transcript_lands_at_the_cursor_and_discard_restores_the_text(test_cx: &mut TestAppContext) {
    let (harness, cx) = harness(test_cx);
    type_text(&harness, "ship the ", cx);

    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    assert_eq!(state(&harness, cx), VoiceControlState::Recording);
    act(&harness, cx, |dictation, _, cx| dictation.stop(cx));

    assert_eq!(text(&harness, cx), "ship the fix");
    assert_eq!(state(&harness, cx), VoiceControlState::Draft);
    act(&harness, cx, Dictation::discard);
    assert_eq!(text(&harness, cx), "ship the ");
    assert_eq!(state(&harness, cx), VoiceControlState::Ready);
}

#[gpui::test]
fn discard_keeps_a_transcript_the_user_has_edited(test_cx: &mut TestAppContext) {
    let (harness, cx) = harness(test_cx);
    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    act(&harness, cx, |dictation, _, cx| dictation.stop(cx));
    type_text(&harness, "fix it properly", cx);

    assert_eq!(state(&harness, cx), VoiceControlState::DraftEdited);
    act(&harness, cx, Dictation::discard);
    assert_eq!(text(&harness, cx), "fix it properly");
}

#[gpui::test]
fn recording_stops_at_its_deadline_without_microphone_frames(test_cx: &mut TestAppContext) {
    let clock = test_cx.executor();
    let (harness, cx) = harness(test_cx);
    type_text(&harness, "ship the ", cx);
    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    clock.advance_clock(Duration::from_secs(59));
    assert_eq!(state(&harness, cx), VoiceControlState::Recording);
    clock.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(text(&harness, cx), "ship the fix");
    assert_eq!(state(&harness, cx), VoiceControlState::Draft);
    assert!(!harness.read_with(cx, |harness, _| *harness.microphone.capturing.borrow()));
    assert_eq!(
        harness.read_with(cx, |harness, cx| {
            harness.dictation.read(cx).notice().map(str::to_owned)
        }),
        Some("Stopped at 60 seconds. Dictate again to continue.".to_owned())
    );
}

#[gpui::test]
fn a_cancelled_recording_cannot_end_its_replacement(test_cx: &mut TestAppContext) {
    let clock = test_cx.executor();
    let (harness, cx) = harness(test_cx);
    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    clock.advance_clock(Duration::from_secs(30));
    act(&harness, cx, |dictation, _, cx| dictation.cancel(cx));
    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    clock.advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(state(&harness, cx), VoiceControlState::Recording);
    clock.advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(state(&harness, cx), VoiceControlState::Draft);
}

#[gpui::test]
fn cancelling_a_recording_stops_the_microphone_and_leaves_the_text_alone(
    test_cx: &mut TestAppContext,
) {
    let (harness, cx) = harness(test_cx);
    type_text(&harness, "keep me", cx);

    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    assert!(harness.read_with(cx, |harness, _| *harness.microphone.capturing.borrow()));
    act(&harness, cx, |dictation, _, cx| dictation.cancel(cx));

    assert!(!harness.read_with(cx, |harness, _| *harness.microphone.capturing.borrow()));
    assert_eq!(text(&harness, cx), "keep me");
    assert_eq!(state(&harness, cx), VoiceControlState::Ready);
}

#[test]
fn transcript_replaces_only_the_pinned_selection() {
    assert_eq!(
        replace_at_selection("one two three", 4..7, "2"),
        Some(("one 2 three".to_owned(), 5))
    );
    assert_eq!(replace_at_selection("é", 1..1, "x"), None);
}
