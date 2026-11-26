use super::*;

#[test]
fn formatted_chords_use_the_same_platform_glyphs_as_palette_keys() {
    assert_eq!(format_chord("secondary-enter").as_deref(), Some("⌘⏎"));
    assert_eq!(format_chord("secondary-shift-s").as_deref(), Some("⇧⌘S"));
}

#[test]
fn defaults_parse_and_have_no_conflicts() {
    for binding in ACTION_BINDINGS {
        assert!(Keystroke::parse(binding.chord).is_ok(), "{}", binding.label);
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
fn loading_ignores_persisted_text_edit_shortcuts() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let path = directory.path().join("keymap.json");
    std::fs::write(
        &path,
        r#"{"open_project_folder":"secondary-a","toggle_sidebar":"secondary-b"}"#,
    )
    .expect("write keymap overrides");

    let state = KeymapState::load_from_path(path);

    assert_eq!(
        state.chord(ActionId::OpenProjectFolder),
        Some("secondary-o")
    );
    assert_eq!(state.chord(ActionId::ToggleSidebar), Some("secondary-b"));
    assert!(!state.is_customized(ActionId::OpenProjectFolder));
}

#[test]
fn lead_chat_shortcut_keeps_existing_action_id_and_discloses_its_target() {
    let action = binding(ActionId::NewWork).unwrap();
    assert_eq!(action.label, "Open lead chat");
    assert_eq!(action.id.key(), "new_work");
    assert_eq!(action.chord, "secondary-n");
    assert_eq!(action.context, "Anywhere");
}

#[test]
fn switch_project_scope_stays_global_for_conflicts() {
    assert_eq!(
        binding(ActionId::SwitchProject).map(|binding| binding.context),
        Some("Anywhere")
    );
    assert!(contexts_overlap(
        binding(ActionId::SwitchProject).unwrap().context,
        binding(ActionId::NewWork).unwrap().context
    ));
    assert!(contexts_overlap(
        binding(ActionId::SwitchProject).unwrap().context,
        binding(ActionId::OpenSettings).unwrap().context
    ));
}

#[test]
fn inbox_retry_action_keeps_its_default() {
    assert_eq!(chord(ActionId::RetryInbox), Some("r"));
    assert_eq!(
        binding(ActionId::RetryInbox).map(|action| action.context),
        Some("In the Inbox when retry is available")
    );
}

#[test]
fn inbox_shortcuts_conflict_with_other_actions_in_the_same_context() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

    assert_eq!(
        state.set(ActionId::RetryInbox, Some("j".to_owned())),
        Err("Inbox choice and navigation keys are reserved".to_owned())
    );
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
fn nested_inbox_bindings_conflict_without_blocking_new_work() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));
    let j = Keystroke::parse("j").expect("j parses");
    let cmd_enter = Keystroke::parse("secondary-enter").expect("Cmd+Enter parses");

    assert_eq!(
        state.set(ActionId::AnswerInbox, Some("j".to_owned())),
        Err("Next".to_owned())
    );
    assert_eq!(
        state.set(ActionId::AnswerInbox, Some("enter".to_owned())),
        Err("Accept".to_owned())
    );
    assert_eq!(
        state.conflicting_action(ActionId::AnswerInbox, &j),
        Some(ActionId::NextInbox)
    );
    assert_eq!(
        state.conflicting_action(ActionId::AnswerInbox, &cmd_enter),
        None
    );

    state.restore_defaults().expect("restore keymap defaults");
    state
        .overrides
        .insert(ActionId::AnswerInbox.key().to_owned(), Some("j".to_owned()));
    assert!(
        state
            .conflicts()
            .contains(&(ActionId::AnswerInbox, ActionId::NextInbox))
    );
    let event = KeyDownEvent {
        keystroke: Keystroke::parse("j").expect("j parses"),
        is_held: false,
        prefer_character_input: false,
    };
    assert!(!matches_state(&event, ActionId::NextInbox, &state));
    assert!(matches_state(&event, ActionId::AnswerInbox, &state));

    assert!(
        state
            .set(ActionId::AnswerInbox, Some("secondary-enter".to_owned()))
            .is_ok()
    );
    assert_eq!(state.conflicts(), Vec::new());
    assert!(matches_state(
        &KeyDownEvent {
            keystroke: Keystroke::parse("secondary-enter").expect("Cmd+Enter parses"),
            is_held: false,
            prefer_character_input: false,
        },
        ActionId::AnswerInbox,
        &state,
    ));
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
fn a_binding_equal_to_its_default_is_not_customized() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

    state
        .set(ActionId::OpenSettings, Some("secondary-,".to_owned()))
        .expect("record the current default");

    assert!(!state.is_customized(ActionId::OpenSettings));
    assert!(!state.customized());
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

#[cfg(target_os = "macos")]
#[test]
fn command_and_secondary_chord_spellings_conflict() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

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
