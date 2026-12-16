use super::*;
use crate::composer_pill::{Composer, ComposerConfig};
use crate::keymap::{ActionId, KeymapState};
use gpui::{Focusable, KeyDownEvent, KeyUpEvent, Keystroke, prelude::*};

struct ComposerHarness {
    composer: Entity<Composer>,
    editor: Entity<TextareaState>,
    microphone: FakeMicrophone,
}

impl Render for ComposerHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.composer.clone())
    }
}

fn mounted_composer<'a>(
    test_cx: &'a mut TestAppContext,
    root: &std::path::Path,
    chord: &str,
) -> (Entity<ComposerHarness>, &'a mut gpui::VisualTestContext) {
    test_cx.update(crate::theme::init_test_app);
    let mut keymap = KeymapState::with_path(root.join("keymap.json"));
    keymap.set(ActionId::Dictate, Some(chord.into())).unwrap();
    test_cx.update(|cx| cx.set_global(keymap));
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let (dictation, microphone) = recording_fixture(editor.clone(), window, cx);
        let composer = cx.new(|cx| {
            Composer::new(
                ComposerConfig {
                    id_prefix: "dictation-key-release",
                    send_label: "Send",
                    empty_send_label: "Write work",
                    max_width: 720.,
                    show_routine: false,
                    show_schedule: false,
                    show_model_chip: false,
                    provider_sign_in: false,
                },
                editor.clone(),
                Some(dictation),
                cx,
            )
        });
        ComposerHarness {
            composer,
            editor,
            microphone,
        }
    });
    window.update(|window, cx| {
        harness
            .read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        window.draw(cx).clear(cx);
    });
    (harness, window)
}

fn key_down(window: &mut gpui::VisualTestContext, chord: &str) {
    window.simulate_event(KeyDownEvent {
        keystroke: crate::keymap::parse_chord(chord).unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
    window.run_until_parked();
}

fn key_up(window: &mut gpui::VisualTestContext, key: &str) {
    window.simulate_event(KeyUpEvent {
        keystroke: Keystroke {
            key: key.into(),
            ..Default::default()
        },
    });
    window.run_until_parked();
}

fn is_capturing(harness: &Entity<ComposerHarness>, window: &mut gpui::VisualTestContext) -> bool {
    window.update(|_, cx| *harness.read(cx).microphone.capturing.borrow())
}

#[gpui::test]
fn recording_shows_only_stop_and_escape_discards_audio_without_changing_draft(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-j");
    window.update(|window, cx| {
        let editor = harness.read(cx).editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_value("keep draft".to_owned(), window, cx);
            editor.set_selected_range(10..10, cx);
        });
    });
    key_down(window, "ctrl-j");
    key_up(window, "j");
    assert!(is_capturing(&harness, window));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let buttons = gpui_kit::base::test_support::snapshots(window);
        assert!(
            buttons
                .iter()
                .any(|item| item.label() == Some("Stop and transcribe"))
        );
        assert!(!buttons.iter().any(|item| matches!(
            item.label(),
            Some("Dictate" | "Cancel recording" | "Cancel voice capture" | "Recording")
        )));
    });
    key_down(window, "escape");
    assert!(!is_capturing(&harness, window));
    assert_eq!(
        window.update(|_, cx| harness.read(cx).editor.read(cx).value()),
        "keep draft"
    );
}
