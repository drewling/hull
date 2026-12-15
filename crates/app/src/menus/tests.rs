use super::install;
use crate::keymap::{self, ActionId, KeymapState};
use gpui::TestAppContext;

fn shown_chords(cx: &TestAppContext, action: &dyn gpui::Action) -> Vec<String> {
    cx.update(|cx| {
        cx.key_bindings()
            .borrow()
            .bindings_for_action(action)
            .map(|binding| {
                binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| keystroke.unparse(gpui::OperatingSystem::Mac))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    })
}

#[gpui::test]
fn keymap_bindings_follow_the_keymap_without_duplicating(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.set_global(KeymapState::load(Some(directory.path())));
        install(cx);
        install(cx);
    });
    assert_eq!(
        shown_chords(cx, &keymap::OpenCommandPalette),
        ["cmd-k"],
        "reinstalling must not stack bindings"
    );
    assert_eq!(
        shown_chords(cx, &keymap::ToggleSidebar),
        ["cmd-\\", "cmd-\\"],
        "the sidebar shortcut is available both normally and while an input owns raw keys"
    );

    cx.update(|cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::OpenCommandPalette, Some("secondary-p".to_owned()))
            .unwrap();
        install(cx);
    });
    assert_eq!(shown_chords(cx, &keymap::OpenCommandPalette), ["cmd-p"]);

    cx.update(|cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::ToggleSidebar, Some("secondary-b".to_owned()))
            .unwrap();
        install(cx);
    });
    assert_eq!(
        shown_chords(cx, &keymap::ToggleSidebar),
        ["cmd-b", "cmd-b"],
        "focused inputs use the remapped sidebar shortcut"
    );

    cx.update(|cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::OpenCommandPalette, None)
            .unwrap();
        cx.global_mut::<KeymapState>()
            .set(ActionId::ToggleSidebar, None)
            .unwrap();
        install(cx);
    });
    assert!(shown_chords(cx, &keymap::OpenCommandPalette).is_empty());
    assert!(shown_chords(cx, &keymap::ToggleSidebar).is_empty());
}
