use super::*;
use crate::composer_pill::{Composer, ComposerConfig};
use crate::keymap::OpenVoiceSettings;
use gpui::{Focusable, KeyDownEvent, Keystroke, prelude::*};

struct Harness {
    composer: Entity<Composer>,
    editor: Entity<TextareaState>,
    opened_voice_settings: bool,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(cx.listener(|this, _: &OpenVoiceSettings, _, _| {
                this.opened_voice_settings = true;
            }))
            .child(self.composer.clone())
    }
}

fn press(window: &mut gpui::VisualTestContext, key: &str) {
    window.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
    window.run_until_parked();
}

impl Harness {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let (dictation, _microphone) = recording_fixture(editor.clone(), window, cx);
        dictation.update(cx, |dictation, _| dictation.model_missing = true);
        let composer = cx.new(|cx| {
            Composer::new(
                ComposerConfig {
                    id_prefix: "missing-model",
                    input_size: crate::theme::COMPOSER_INPUT_SIZE,
                    send_label: "Send",
                    empty_send_label: "Write work",
                    max_width: 720.,
                    show_routine: false,
                    show_schedule: false,
                    retry_button: false,
                    show_model_chip: false,
                    provider_sign_in: false,
                    reserve_model_status_line: false,
                },
                editor.clone(),
                Some(dictation),
                cx,
            )
        });
        Self {
            composer,
            editor,
            opened_voice_settings: false,
        }
    }
}

#[gpui::test]
fn the_microphone_without_a_model_follows_attach_file_in_tab_order_and_opens_voice_settings(
    test_cx: &mut TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(Harness::new);
    window.update(|window, cx| {
        harness
            .read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        window.draw(cx).clear(cx);
    });
    press(window, "tab");
    window.update(|window, cx| {
        let harness = harness.read(cx);
        let editor = harness.editor.read(cx).focus_handle(cx);
        assert!(!editor.is_focused(window), "Tab leaves the message");
        assert!(
            harness
                .composer
                .read(cx)
                .focus
                .attach_file
                .is_focused(window),
            "the new file control is the next Tab stop"
        );
    });
    press(window, "tab");
    window.update(|window, cx| {
        assert!(
            harness
                .read(cx)
                .composer
                .read(cx)
                .focus
                .voice
                .is_focused(window),
            "the microphone remains reachable after Attach file"
        );
    });
    press(window, "enter");
    window.update(|_, cx| {
        assert!(
            harness.read(cx).opened_voice_settings,
            "the microphone opens Settings > Voice after the file control"
        );
    });
}
