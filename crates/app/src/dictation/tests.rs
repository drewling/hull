use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, Subscription, TestAppContext,
    Window, div, px,
};
use gpui_component::{
    input::{InlineToken, TextareaState},
    speech::{
        AudioFormat, AudioInput, AudioSink, RecognitionSession, SpeechError, SpeechRecognizer,
        SpeechSink, SpeechState,
    },
};

use super::{Dictation, replace_at_selection};

mod key_release;
use crate::{
    composer_pill::{Composer, ComposerConfig},
    voice_controls::VoiceControlState,
};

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
        sink.hypothesis("fi", cx);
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
    composer: Entity<Composer>,
    dictation: Entity<Dictation>,
    editor: Entity<TextareaState>,
    microphone: FakeMicrophone,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        // The window stretches the root, so the composer is measured one level down.
        div().child(
            div()
                .w(px(600.))
                .debug_selector(|| "composer".to_owned())
                .child(self.composer.clone()),
        )
    }
}

fn drawn_composer(cx: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    cx.debug_bounds("composer").expect("the composer")
}

fn harness(test_cx: &mut TestAppContext) -> (Entity<Harness>, &mut gpui::VisualTestContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let (dictation, microphone) = recording_fixture(editor.clone(), window, cx);
        let composer = cx.new(|cx| {
            Composer::new(
                ComposerConfig {
                    id_prefix: "dictation-test",
                    send_label: "Send",
                    empty_send_label: "Write work",
                    max_width: 600.,
                    show_routine: false,
                    show_schedule: false,
                    show_model_chip: false,
                    provider_sign_in: false,
                },
                editor.clone(),
                Some(dictation.clone()),
                cx,
            )
        });
        Harness {
            composer,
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

fn draft_words(harness: &Entity<Harness>, cx: &mut gpui::VisualTestContext) -> Option<String> {
    cx.update(|_, cx| {
        let dictation = harness.read(cx).dictation.clone();
        dictation.read(cx).draft_preview(cx).map(|(text, words)| {
            format!(
                "{}[{}]{}",
                &text[..words.start],
                &text[words.clone()],
                &text[words.end..]
            )
        })
    })
}

fn text(harness: &Entity<Harness>, cx: &mut gpui::VisualTestContext) -> String {
    cx.update(|_, cx| harness.read(cx).editor.read(cx).value().to_string())
}

fn cursor(harness: &Entity<Harness>, cx: &mut gpui::VisualTestContext) -> std::ops::Range<usize> {
    cx.update(|_, cx| harness.read(cx).editor.read(cx).selected_range())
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
fn transcript_lands_at_the_cursor_and_discard_restores_text_and_cursor(
    test_cx: &mut TestAppContext,
) {
    let (harness, cx) = harness(test_cx);
    cx.update(|window, cx| {
        let editor = harness.read(cx).editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_value("/review ship the  today", window, cx);
            let token = InlineToken::new("review", "/review").with_label("/review");
            editor
                .replace_range_with_token(0..7, token, window, cx)
                .unwrap();
            editor.set_selected_range(17..17, cx);
        });
    });

    let idle = drawn_composer(cx);
    act(&harness, cx, |dictation, _, cx| dictation.begin(cx));
    assert_eq!(state(&harness, cx), VoiceControlState::Recording);
    // The words are drawn over the editor's own text, so the composer does not grow to hold them.
    assert_eq!(drawn_composer(cx), idle);
    let typed = harness.read_with(cx, |harness, cx| harness.editor.read(cx).text_bounds());
    assert_eq!(
        cx.debug_bounds("dictation-draft").map(|draft| draft.origin),
        typed.map(|typed| typed.origin)
    );
    // The words so far are drawn where they will land, and stay out of the text, where they
    // could be sent.
    assert_eq!(
        draft_words(&harness, cx).as_deref(),
        Some("/review ship the [fi] today")
    );
    assert_eq!(text(&harness, cx), "/review ship the  today");
    act(&harness, cx, |dictation, _, cx| dictation.stop(cx));
    assert_eq!(draft_words(&harness, cx), None);

    assert_eq!(text(&harness, cx), "/review ship the fix today");
    assert_eq!(cursor(&harness, cx), 20..20);
    assert_eq!(state(&harness, cx), VoiceControlState::Draft);
    act(&harness, cx, Dictation::discard);
    assert_eq!(text(&harness, cx), "/review ship the  today");
    assert_eq!(cursor(&harness, cx), 17..17);
    // Dictating leaves a skill chip elsewhere in the draft alone.
    assert_eq!(
        harness.read_with(cx, |harness, cx| harness.editor.read(cx).tokens().len()),
        1
    );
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
    assert_eq!(draft_words(&harness, cx), None);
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
