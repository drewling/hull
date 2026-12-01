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
                    reserve_model_status_line: false,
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
        keystroke: Keystroke::parse(chord).unwrap(),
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

fn modifiers(window: &mut gpui::VisualTestContext, modifiers: gpui::Modifiers) {
    window.simulate_event(gpui::ModifiersChangedEvent {
        modifiers,
        ..Default::default()
    });
    window.run_until_parked();
}

fn is_capturing(harness: &Entity<ComposerHarness>, window: &mut gpui::VisualTestContext) -> bool {
    window.update(|_, cx| *harness.read(cx).microphone.capturing.borrow())
}

#[gpui::test]
fn remapped_hold_ignores_unrelated_release_and_stops_on_original_key_after_remap(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let clock = cx.executor();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    key_down(window, "ctrl-k");
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    assert!(
        is_capturing(&harness, window),
        "hold starts the fake microphone"
    );
    modifiers(
        window,
        gpui::Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        },
    );
    modifiers(
        window,
        gpui::Modifiers {
            control: true,
            ..Default::default()
        },
    );
    assert!(
        is_capturing(&harness, window),
        "unrelated modifier must not stop the hold"
    );
    window.update(|_, cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::Dictate, Some("ctrl-l".into()))
            .unwrap()
    });
    key_up(window, "k");
    assert!(
        !is_capturing(&harness, window),
        "the original physical key must stop after a remap"
    );
    assert_eq!(
        window.update(|_, cx| harness.read(cx).editor.read(cx).value()),
        "fix"
    );
}

#[gpui::test]
fn remapped_hold_stops_when_its_control_modifier_is_released(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let clock = cx.executor();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    key_down(window, "ctrl-k");
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    assert!(is_capturing(&harness, window));
    modifiers(window, gpui::Modifiers::default());
    assert!(
        !is_capturing(&harness, window),
        "releasing the active chord modifier must stop recording"
    );
    key_up(window, "k");
    assert!(
        !is_capturing(&harness, window),
        "later primary-key release must not restart recording"
    );
}

#[gpui::test]
fn pointer_hold_ignores_modifier_changes_and_stops_on_pointer_release(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let clock = cx.executor();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    let position = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dictate"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_mouse_down(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    assert!(is_capturing(&harness, window));
    modifiers(
        window,
        gpui::Modifiers {
            control: true,
            ..Default::default()
        },
    );
    assert!(
        is_capturing(&harness, window),
        "pressing a modifier must not cancel pointer holds"
    );
    modifiers(window, gpui::Modifiers::default());
    assert!(
        is_capturing(&harness, window),
        "modifier changes must not cancel pointer holds"
    );
    key_up(window, "d");
    assert!(
        is_capturing(&harness, window),
        "unrelated key-up must not cancel pointer holds"
    );
    window.simulate_mouse_up(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window.run_until_parked();
    assert!(!is_capturing(&harness, window));
}

#[gpui::test]
fn default_chord_stops_when_its_shift_modifier_is_released(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let clock = cx.executor();
    let (harness, window) = mounted_composer(cx, root.path(), "cmd-shift-d");
    key_down(window, "cmd-shift-d");
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    assert!(is_capturing(&harness, window));
    modifiers(window, gpui::Modifiers::command());
    assert!(
        !is_capturing(&harness, window),
        "default Shift release stops recording"
    );
}

#[gpui::test]
fn escape_cancels_a_remapped_hold_without_later_release_restarting_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let clock = cx.executor();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    key_down(window, "ctrl-k");
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    assert!(is_capturing(&harness, window));
    key_down(window, "escape");
    assert!(!is_capturing(&harness, window));
    key_up(window, "k");
    assert!(
        !is_capturing(&harness, window),
        "release after cancel must not restart recording"
    );
}

#[gpui::test]
fn recording_shows_only_stop_and_escape_discards_audio_without_changing_draft(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    window.update(|window, cx| {
        let editor = harness.read(cx).editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_value("keep draft".to_owned(), window, cx);
            editor.set_selected_range(10..10, cx);
        });
    });
    key_down(window, "ctrl-k");
    key_up(window, "k");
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

#[gpui::test]
fn escape_after_keyboard_record_control_cancels_capture(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    for _ in 0..8 {
        window.simulate_keystrokes("tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Dictate") && item.focused() == Some(true))
        });
        if focused {
            break;
        }
    }
    window.simulate_keystrokes("space");
    window.run_until_parked();
    assert!(is_capturing(&harness, window));
    key_down(window, "escape");
    assert!(!is_capturing(&harness, window));
}

#[gpui::test]
fn recording_stop_control_transcribes_audio(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    key_down(window, "ctrl-k");
    key_up(window, "k");
    assert!(is_capturing(&harness, window));
    let stop = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Stop and transcribe"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(stop, gpui::Modifiers::default());
    window.run_until_parked();
    assert!(!is_capturing(&harness, window));
    assert_eq!(
        window.update(|_, cx| harness.read(cx).editor.read(cx).value()),
        "fix"
    );
}

#[gpui::test]
fn remapped_short_press_toggles_recording(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (harness, window) = mounted_composer(cx, root.path(), "ctrl-k");
    key_down(window, "ctrl-k");
    key_up(window, "k");
    assert!(
        is_capturing(&harness, window),
        "short release toggles recording on"
    );
    key_down(window, "ctrl-k");
    key_up(window, "k");
    assert!(
        !is_capturing(&harness, window),
        "a second short press stops recording"
    );
}
