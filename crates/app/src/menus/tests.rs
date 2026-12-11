use super::install;
use crate::keymap::{self, ActionId, KeymapState};
use gpui::TestAppContext;

fn shown_chords(cx: &TestAppContext, action: &dyn gpui::Action) -> Vec<String> {
    let os = if cfg!(windows) {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Mac
    };
    cx.update(|cx| {
        cx.key_bindings()
            .borrow()
            .bindings_for_action(action)
            .map(|binding| {
                binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| keystroke.unparse(os))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    })
}

#[gpui::test]
fn menu_shortcuts_follow_the_keymap_without_duplicating(cx: &mut TestAppContext) {
    let [default_chord, updated_chord] = if cfg!(windows) {
        ["ctrl-k", "ctrl-p"]
    } else {
        ["cmd-k", "cmd-p"]
    };
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.set_global(KeymapState::load(Some(directory.path())));
        install(cx);
        install(cx);
    });
    assert_eq!(
        shown_chords(cx, &keymap::OpenCommandPalette),
        [default_chord],
        "reinstalling must not stack bindings"
    );

    cx.update(|cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::OpenCommandPalette, Some("secondary-p".to_owned()))
            .unwrap();
        install(cx);
    });
    assert_eq!(
        shown_chords(cx, &keymap::OpenCommandPalette),
        [updated_chord]
    );

    cx.update(|cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::OpenCommandPalette, None)
            .unwrap();
        install(cx);
    });
    assert!(shown_chords(cx, &keymap::OpenCommandPalette).is_empty());
}
