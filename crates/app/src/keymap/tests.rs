use super::*;

#[test]
fn palette_keycaps_keep_named_keys_and_literal_plus_intact() {
    let shift = if cfg!(target_os = "macos") {
        "⇧"
    } else {
        "Shift"
    };
    assert_eq!(
        Kbd::key_labels(&parse_chord("shift-pagedown").unwrap()),
        [shift, "Page Down"]
    );
    let ctrl = if cfg!(target_os = "macos") {
        "⌃"
    } else {
        "Ctrl"
    };
    assert_eq!(
        Kbd::key_labels(&parse_chord("ctrl-+").unwrap()),
        [ctrl, "+"]
    );
    assert_eq!(Kbd::key_labels(&parse_chord("f12").unwrap()), ["F12"]);
}

#[cfg(windows)]
#[test]
fn windows_secondary_shortcuts_match_and_display_ctrl() {
    let state = KeymapState::default();
    for (native, action, label) in [
        ("ctrl-k", ActionId::OpenCommandPalette, "Ctrl+K"),
        ("ctrl-\\", ActionId::ToggleSidebar, "Ctrl+\\"),
        ("ctrl-,", ActionId::OpenSettings, "Ctrl+,"),
    ] {
        let event = KeyDownEvent {
            keystroke: Keystroke::parse(native).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        assert!(matches_state(&event, action, &state), "{native}");
        assert_eq!(display_state_chord(action, &state).as_deref(), Some(label));
    }
    let windows_key = KeyDownEvent {
        keystroke: Keystroke::parse("win-k").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    assert!(!matches_state(
        &windows_key,
        ActionId::OpenCommandPalette,
        &state
    ));
    assert!(chords_match("ctrl-k", "secondary-k"));
}

#[test]
fn defaults_parse_and_have_no_conflicts() {
    for binding in ACTION_BINDINGS {
        assert!(parse_chord(binding.chord).is_ok(), "{}", binding.label);
    }
    assert_eq!(KeymapState::default().conflicts(), Vec::new());
    assert_eq!(chord(ActionId::Dictate), Some("secondary-shift-d"));
    assert_eq!(chord(ActionId::FindInChat), Some("secondary-f"));
    for action in [ActionId::NewWork, ActionId::AnswerInbox] {
        assert!(contexts_overlap(
            binding(ActionId::Dictate).unwrap().context,
            binding(action).unwrap().context
        ));
    }
}

#[test]
fn editing_a_shortcut_preserves_removed_action_overrides() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let path = directory.path().join("keymap.json");
    std::fs::write(
        &path,
        r#"{"snooze_inbox":"h","retry_stopped_run":"secondary-shift-r","start_work":"secondary-enter","schedule_work":"secondary-shift-s"}"#,
    )
    .expect("write prior keymap");
    let mut state = KeymapState::load_from_path(path.clone());
    state
        .set(ActionId::RetryInbox, Some("t".to_owned()))
        .expect("save shortcut");
    let saved: BTreeMap<String, Option<String>> =
        serde_json::from_slice(&std::fs::read(path).expect("read keymap")).expect("parse keymap");
    assert_eq!(
        saved.get("snooze_inbox").and_then(Option::as_deref),
        Some("h")
    );
    assert_eq!(
        saved.get("retry_stopped_run").and_then(Option::as_deref),
        Some("secondary-shift-r")
    );
    assert_eq!(
        saved.get("start_work").and_then(Option::as_deref),
        Some("secondary-enter")
    );
    assert_eq!(
        saved.get("schedule_work").and_then(Option::as_deref),
        Some("secondary-shift-s")
    );
}

#[test]
fn loading_ignores_overlong_chords_and_preserves_other_overrides() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let path = directory.path().join("keymap.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"open_settings":"{}","toggle_sidebar":"secondary-b","open_project_folder":null}}"#,
            "a".repeat(MAX_KEYMAP_CHORD_CHARS + 1)
        ),
    )
    .expect("write keymap overrides");

    let state = KeymapState::load_from_path(path);

    assert_eq!(state.chord(ActionId::OpenSettings), Some("secondary-,"));
    assert_eq!(state.chord(ActionId::ToggleSidebar), Some("secondary-b"));
    assert_eq!(state.chord(ActionId::OpenProjectFolder), None);
}

#[test]
fn retry_cannot_take_inbox_choice_or_navigation_keys() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

    for chord in ["1", "2", "up", "down", "j", "k"] {
        assert_eq!(
            state.set(ActionId::RetryInbox, Some(chord.to_owned())),
            Err("Inbox choice and navigation keys are reserved".to_owned()),
            "Retry must not take {chord}"
        );
    }

    let up = Keystroke::parse("up").expect("Up parses");
    assert!(inbox_local_key_conflict(ActionId::RetryInbox, &up));
    assert!(!inbox_local_key_conflict(ActionId::AcceptInbox, &up));
}

#[test]
fn recording_refuses_duplicate_chords_and_allows_unbinding() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let path = directory.path().join("keymap.json");
    let mut state = KeymapState::with_path(path.clone());
    assert!(
        state
            .set(ActionId::OpenSettings, Some("secondary-k".to_owned()))
            .is_err()
    );
    assert!(state.set(ActionId::ToggleSidebar, None).is_ok());
    assert_eq!(state.chord(ActionId::ToggleSidebar), None);
    let loaded = KeymapState::load_from_path(path);
    assert_eq!(loaded.chord(ActionId::ToggleSidebar), None);
}

#[test]
fn recording_refuses_text_editing_chords() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));
    for chord in ["secondary-a", "secondary-c", "secondary-z", "ctrl-v"] {
        assert!(
            state
                .set(ActionId::OpenSettings, Some(chord.to_owned()))
                .is_err()
        );
    }
    assert!(
        state
            .set(ActionId::OpenSettings, Some("secondary-shift-z".to_owned()))
            .is_ok()
    );
}

#[test]
fn parsed_aliases_are_conflicts_when_recording_and_listing_bindings() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

    assert!(
        state
            .set(ActionId::OpenCommandPalette, Some("super-k".to_owned()))
            .is_ok()
    );
    assert_eq!(
        state.set(ActionId::OpenSettings, Some("cmd-k".to_owned())),
        Err("Command palette".to_owned())
    );

    state.overrides.insert(
        ActionId::OpenSettings.key().to_owned(),
        Some("cmd-k".to_owned()),
    );
    assert!(
        state
            .conflicts()
            .contains(&(ActionId::OpenCommandPalette, ActionId::OpenSettings))
    );
}

#[test]
fn four_modifiers_show_as_the_hyper_symbol_and_other_chords_are_unchanged() {
    assert_eq!(
        format_chord("secondary-ctrl-alt-shift-h").as_deref(),
        Some("✦H")
    );
    assert_eq!(
        format_chord("shift-ctrl-alt-secondary-k").as_deref(),
        Some("✦K")
    );
    assert_eq!(format_chord("secondary-shift-k").as_deref(), Some("⇧⌘K"));
    assert_eq!(format_chord("ctrl-alt-shift-h").as_deref(), Some("⌃⌥⇧H"));
}

#[test]
fn screen_readers_get_every_modifier_name_for_hyper() {
    let stroke = parse_chord("secondary-ctrl-alt-shift-h").unwrap();
    assert_eq!(spoken_chord(&stroke), "Control Option Shift Command H");
}

#[test]
fn the_global_quick_entry_shortcut_conflicts_with_a_saved_in_app_chord_on_actual_keys() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));
    assert_eq!(
        state.chord(ActionId::QuickEntry),
        Some("secondary-ctrl-alt-shift-h")
    );
    assert_eq!(
        state.set(
            ActionId::OpenSettings,
            Some(
                if cfg!(windows) {
                    "ctrl-alt-shift-h"
                } else {
                    "shift-ctrl-alt-cmd-h"
                }
                .to_owned()
            )
        ),
        Err("Quick Entry from any app".to_owned())
    );
}

#[test]
fn a_recorded_chord_unparses_to_the_same_keystroke_in_the_keymap() {
    for chord in [
        "cmd-k",
        "fn-f5",
        "ctrl-alt-shift-cmd-h",
        "fn-ctrl-alt-cmd-left",
        "alt-space",
    ] {
        let stroke = parse_chord(chord).unwrap();
        let saved = stroke.unparse(gpui::OperatingSystem::Mac);
        let reparsed = parse_chord(&saved).unwrap();
        assert_eq!(
            (reparsed.modifiers, reparsed.key),
            (stroke.modifiers, stroke.key)
        );
    }
    assert!(parse_chord("fn-f5").unwrap().modifiers.function);
}
