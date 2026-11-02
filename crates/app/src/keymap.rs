use gpui::{KeyDownEvent, KeybindingKeystroke, Keystroke};
use gpui_component::kbd::Kbd;
use std::{collections::BTreeMap, fs, path::PathBuf};

gpui::actions!(hull_keymap, [OpenSettings]);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ActionId {
    OpenCommandPalette,
    ToggleSidebar,
    OpenSettings,
    SwitchProject,
    NewWork,
    StartWork,
    Dictate,
    ScheduleWork,
    SeatControl,
    AcceptInbox,
    AnswerInbox,
    NextInbox,
    PreviousInbox,
    SnoozeInbox,
    RejectInbox,
    RetryInbox,
    RetryStoppedRun,
    OpenInbox,
    OpenAwayBriefing,
    BackToRecentlyDone,
    FindInChat,
}

impl ActionId {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::OpenCommandPalette => "open_command_palette",
            Self::ToggleSidebar => "toggle_sidebar",
            Self::OpenSettings => "open_settings",
            Self::SwitchProject => "switch_project",
            Self::NewWork => "new_work",
            Self::StartWork => "start_work",
            Self::Dictate => "dictate",
            Self::ScheduleWork => "schedule_work",
            Self::SeatControl => "seat_control",
            Self::AcceptInbox => "accept_inbox",
            Self::AnswerInbox => "answer_inbox",
            Self::NextInbox => "next_inbox",
            Self::PreviousInbox => "previous_inbox",
            Self::SnoozeInbox => "snooze_inbox",
            Self::RejectInbox => "reject_inbox",
            Self::RetryInbox => "retry_inbox",
            Self::RetryStoppedRun => "retry_stopped_run",
            Self::OpenInbox => "open_inbox",
            Self::OpenAwayBriefing => "open_away_briefing",
            Self::BackToRecentlyDone => "back_to_recently_done",
            Self::FindInChat => "find_in_chat",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ActionBinding {
    pub id: ActionId,
    pub label: &'static str,
    pub section: &'static str,
    pub chord: &'static str,
    pub context: &'static str,
}

/// Ordered dispatch table. Scoped bindings may share a chord when their
/// contexts differ; `Anywhere` overlaps every context. Within overlapping
/// contexts, the first action wins and the settings page marks both rows.
pub(crate) const ACTION_BINDINGS: &[ActionBinding] = &[
    ActionBinding {
        id: ActionId::OpenCommandPalette,
        label: "Command palette",
        section: "General",
        chord: "secondary-k",
        context: "Anywhere",
    },
    ActionBinding {
        id: ActionId::ToggleSidebar,
        label: "Toggle sidebar",
        section: "General",
        chord: "secondary-\\",
        context: "Anywhere",
    },
    ActionBinding {
        id: ActionId::OpenSettings,
        label: "Settings",
        section: "General",
        chord: "secondary-,",
        context: "Anywhere",
    },
    ActionBinding {
        id: ActionId::NewWork,
        label: "New work",
        section: "Work",
        chord: "secondary-n",
        context: "Anywhere",
    },
    ActionBinding {
        id: ActionId::StartWork,
        label: "Start work",
        section: "Work",
        chord: "secondary-enter",
        context: "New Work is open",
    },
    ActionBinding {
        id: ActionId::Dictate,
        label: "Dictate",
        section: "Composer",
        chord: "secondary-shift-d",
        context: "Composer focused",
    },
    ActionBinding {
        id: ActionId::ScheduleWork,
        label: "Schedule work",
        section: "Work",
        chord: "secondary-shift-s",
        context: "New Work is open",
    },
    ActionBinding {
        id: ActionId::SeatControl,
        label: "Take control / Hand back",
        section: "Seat",
        chord: "secondary-shift-t",
        context: "Selected seat",
    },
    ActionBinding {
        id: ActionId::AcceptInbox,
        label: "Accept",
        section: "Inbox",
        chord: "enter",
        context: "In the Inbox",
    },
    ActionBinding {
        id: ActionId::AnswerInbox,
        label: "Answer selected question",
        section: "Inbox",
        chord: "secondary-enter",
        context: "Selected Inbox question",
    },
    ActionBinding {
        id: ActionId::NextInbox,
        label: "Next",
        section: "Inbox",
        chord: "j",
        context: "In the Inbox",
    },
    ActionBinding {
        id: ActionId::PreviousInbox,
        label: "Previous",
        section: "Inbox",
        chord: "k",
        context: "In the Inbox",
    },
    ActionBinding {
        id: ActionId::SnoozeInbox,
        label: "Snooze",
        section: "Inbox",
        chord: "h",
        context: "In the Inbox",
    },
    ActionBinding {
        id: ActionId::RejectInbox,
        label: "Reject proposal",
        section: "Inbox",
        chord: "x",
        context: "In the Inbox when a proposal can be rejected",
    },
    ActionBinding {
        id: ActionId::RetryInbox,
        label: "Retry",
        section: "Inbox",
        chord: "r",
        context: "In the Inbox when retry is available",
    },
    ActionBinding {
        id: ActionId::OpenInbox,
        label: "Open Inbox",
        section: "Inbox",
        chord: "secondary-i",
        context: "Anywhere",
    },
    ActionBinding {
        id: ActionId::OpenAwayBriefing,
        label: "Open Away briefing",
        section: "Navigation",
        chord: "f1",
        context: "Anywhere",
    },
    ActionBinding {
        id: ActionId::BackToRecentlyDone,
        label: "Back to Recently done",
        section: "Navigation",
        chord: "secondary-[",
        context: "Recently done detail",
    },
    ActionBinding {
        id: ActionId::RetryStoppedRun,
        label: "Retry stopped run",
        section: "Inbox",
        chord: "secondary-shift-r",
        context: "In the Inbox when a stopped run can be retried",
    },
    ActionBinding {
        id: ActionId::SwitchProject,
        label: "Switch project",
        section: "Navigation",
        chord: "secondary-shift-o",
        context: "Anywhere except while New Work is open",
    },
    ActionBinding {
        id: ActionId::FindInChat,
        label: "Find in chat",
        section: "Chat",
        chord: "secondary-f",
        context: "Hull chat",
    },
];

#[derive(Clone, Debug)]
pub(crate) struct KeymapState {
    overrides: BTreeMap<String, Option<String>>,
    pub file_path: PathBuf,
    pub file_error_line: Option<usize>,
}

impl gpui::Global for KeymapState {}

impl Default for KeymapState {
    fn default() -> Self {
        Self::with_path(keymap_path())
    }
}

impl KeymapState {
    pub(crate) fn with_path(file_path: PathBuf) -> Self {
        Self {
            overrides: BTreeMap::new(),
            file_path,
            file_error_line: None,
        }
    }

    pub(crate) fn load() -> Self {
        Self::load_from_path(keymap_path())
    }

    pub(crate) fn load_from_path(file_path: PathBuf) -> Self {
        let mut state = Self::with_path(file_path);
        let content = match fs::read_to_string(&state.file_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return state,
            Err(_) => {
                state.file_error_line = Some(1);
                return state;
            }
        };
        match serde_json::from_str::<BTreeMap<String, Option<String>>>(&content) {
            Ok(overrides) => {
                state.overrides = overrides
                    .into_iter()
                    .filter(|(key, _)| ACTION_BINDINGS.iter().any(|item| item.id.key() == key))
                    .collect();
            }
            Err(error) => state.file_error_line = Some(error.line()),
        }
        state
    }

    pub(crate) fn chord(&self, id: ActionId) -> Option<&str> {
        self.overrides
            .get(id.key())
            .map_or_else(|| binding(id).map(|item| item.chord), Option::as_deref)
    }

    pub(crate) fn is_customized(&self, id: ActionId) -> bool {
        self.chord(id) != binding(id).map(|item| item.chord)
    }

    pub(crate) fn set(&mut self, id: ActionId, chord: Option<String>) -> Result<(), String> {
        if let Some(ref chord) = chord {
            let parsed_chord = Keystroke::parse(chord)
                .map_err(|_| "That key combination cannot be used".to_owned())?;
            if inbox_local_key_conflict(id, &parsed_chord) {
                return Err("Inbox choice and navigation keys are reserved".to_owned());
            }
            if let Some(conflict) = self.conflicting_action(id, &parsed_chord) {
                let conflict = binding(conflict).map_or("Unknown action", |item| item.label);
                return Err(conflict.to_owned());
            }
        }
        let previous = self.overrides.clone();
        self.set_override(id, chord);
        if let Err(error) = self.persist() {
            self.overrides = previous;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn conflicting_action(&self, id: ActionId, chord: &Keystroke) -> Option<ActionId> {
        ACTION_BINDINGS.iter().find_map(|item| {
            (item.id != id
                && binding(id).is_some_and(|target| contexts_overlap(item.context, target.context))
                && self
                    .chord(item.id)
                    .and_then(|existing| Keystroke::parse(existing).ok())
                    .as_ref()
                    == Some(chord))
            .then_some(item.id)
        })
    }

    pub(crate) fn swap(
        &mut self,
        id: ActionId,
        chord: String,
        expected_conflict: ActionId,
    ) -> Result<(), String> {
        let parsed_chord = Keystroke::parse(&chord)
            .map_err(|_| "That key combination cannot be used".to_owned())?;
        if inbox_local_key_conflict(id, &parsed_chord) {
            return Err("Inbox choice and navigation keys are reserved".to_owned());
        }
        if self.conflicting_action(id, &parsed_chord) != Some(expected_conflict) {
            return Err("The shortcut conflict changed. Record the shortcut again.".to_owned());
        }

        let previous = self.overrides.clone();
        let previous_chord = self.chord(id).map(str::to_owned);
        if previous_chord
            .as_deref()
            .and_then(|chord| Keystroke::parse(chord).ok())
            .is_some_and(|chord| inbox_local_key_conflict(expected_conflict, &chord))
        {
            return Err("Inbox choice and navigation keys are reserved".to_owned());
        }
        self.set_override(id, Some(chord));
        self.set_override(expected_conflict, previous_chord);
        if let Err(error) = self.persist() {
            self.overrides = previous;
            return Err(error);
        }
        Ok(())
    }

    fn set_override(&mut self, id: ActionId, chord: Option<String>) {
        if chord.as_deref() == binding(id).map(|item| item.chord) {
            self.overrides.remove(id.key());
        } else {
            self.overrides.insert(id.key().to_owned(), chord);
        }
    }

    pub(crate) fn reset(&mut self, id: ActionId) -> Result<(), String> {
        let previous = self.overrides.clone();
        self.overrides.remove(id.key());
        if let Err(error) = self.persist() {
            self.overrides = previous;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn restore_defaults(&mut self) -> Result<(), String> {
        let previous = std::mem::take(&mut self.overrides);
        if let Err(error) = self.persist() {
            self.overrides = previous;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn restore_from(&mut self, previous: &Self) -> Result<(), String> {
        let current = self.overrides.clone();
        self.overrides = previous.overrides.clone();
        if let Err(error) = self.persist() {
            self.overrides = current;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn customized(&self) -> bool {
        ACTION_BINDINGS
            .iter()
            .any(|item| self.is_customized(item.id))
    }

    pub(crate) fn conflicts(&self) -> Vec<(ActionId, ActionId)> {
        let mut conflicts = Vec::new();
        for (index, first) in ACTION_BINDINGS.iter().enumerate() {
            let Some(first_chord) = self.chord(first.id) else {
                continue;
            };
            for second in ACTION_BINDINGS.iter().skip(index + 1) {
                if contexts_overlap(first.context, second.context)
                    && self
                        .chord(second.id)
                        .is_some_and(|second_chord| chords_match(first_chord, second_chord))
                {
                    conflicts.push((first.id, second.id));
                }
            }
        }
        conflicts
    }

    fn persist(&mut self) -> Result<(), String> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let content =
            serde_json::to_string_pretty(&self.overrides).map_err(|error| error.to_string())?;
        fs::write(&self.file_path, format!("{content}\n")).map_err(|error| error.to_string())?;
        self.file_error_line = None;
        Ok(())
    }
}

fn inbox_local_key_conflict(id: ActionId, chord: &Keystroke) -> bool {
    matches!(
        id,
        ActionId::RejectInbox | ActionId::RetryInbox | ActionId::RetryStoppedRun
    ) && ["1", "2", "up", "down", "j", "k"]
        .iter()
        .filter_map(|key| Keystroke::parse(key).ok())
        .any(|local_key| &local_key == chord)
}

fn contexts_overlap(left: &str, right: &str) -> bool {
    let left_in_inbox = left == "In the Inbox" || context_contains("In the Inbox", left);
    let right_in_inbox = right == "In the Inbox" || context_contains("In the Inbox", right);
    context_is_global(left)
        || context_is_global(right)
        || (left_in_inbox && right_in_inbox)
        || (left == "Composer focused" && context_has_composer(right))
        || (right == "Composer focused" && context_has_composer(left))
        || left == right
        || context_contains(left, right)
        || context_contains(right, left)
}

fn context_has_composer(context: &str) -> bool {
    matches!(
        context,
        "New Work is open" | "Selected Inbox question" | "Selected seat" | "In the Inbox"
    )
}

fn context_is_global(context: &str) -> bool {
    context == "Anywhere" || context.starts_with("Anywhere except ")
}

fn context_contains(parent: &str, child: &str) -> bool {
    parent == "In the Inbox"
        && matches!(
            child,
            "Selected Inbox question"
                | "In the Inbox when a proposal can be rejected"
                | "In the Inbox when retry is available"
                | "In the Inbox when a stopped run can be retried"
        )
}

fn chords_match(left: &str, right: &str) -> bool {
    Keystroke::parse(left)
        .ok()
        .zip(Keystroke::parse(right).ok())
        .is_some_and(|(left, right)| left == right)
}

fn keymap_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Application Support/Hull/keymap.json");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Hull/keymap.json");
        }
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(config).join("hull/keymap.json");
    }
    std::env::var_os("HOME").map_or_else(
        || PathBuf::from("keymap.json"),
        |home| PathBuf::from(home).join(".config/hull/keymap.json"),
    )
}

pub(crate) fn binding(id: ActionId) -> Option<&'static ActionBinding> {
    ACTION_BINDINGS.iter().find(|binding| binding.id == id)
}

pub(crate) fn chord(id: ActionId) -> Option<&'static str> {
    binding(id).map(|binding| binding.chord)
}

pub(crate) fn matches_state(event: &KeyDownEvent, id: ActionId, state: &KeymapState) -> bool {
    let Some(chord) = state.chord(id) else {
        return false;
    };
    if !matches_chord(event, Some(chord)) {
        return false;
    }
    let Some(action_context) = binding(id).map(|binding| binding.context) else {
        return false;
    };
    !ACTION_BINDINGS
        .iter()
        .take_while(|candidate| candidate.id != id)
        .any(|candidate| {
            contexts_overlap(candidate.context, action_context)
                && state.chord(candidate.id) == Some(chord)
        })
}

fn matches_chord(event: &KeyDownEvent, chord: Option<&str>) -> bool {
    chord
        .and_then(|chord| Keystroke::parse(chord).ok())
        .map(KeybindingKeystroke::from_keystroke)
        .is_some_and(|target| event.keystroke.should_match(&target))
}

pub(crate) fn display_state_chord(id: ActionId, state: &KeymapState) -> Option<String> {
    format_chord(state.chord(id)?)
}

pub(crate) fn format_chord(chord: &str) -> Option<String> {
    Keystroke::parse(chord)
        .ok()
        .map(|stroke| Kbd::format(&stroke))
}

pub(crate) fn format_keystroke(stroke: &Keystroke) -> String {
    Kbd::format(stroke)
}

#[cfg(test)]
mod tests {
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
        for action in [
            ActionId::NewWork,
            ActionId::StartWork,
            ActionId::AnswerInbox,
        ] {
            assert!(contexts_overlap(
                binding(ActionId::Dictate).unwrap().context,
                binding(action).unwrap().context
            ));
        }
    }

    #[test]
    fn recently_done_back_shortcut_is_contextual_and_editable() {
        let binding = binding(ActionId::BackToRecentlyDone).expect("registered action");
        assert_eq!(binding.chord, "secondary-[");
        assert_eq!(binding.section, "Navigation");
        assert_eq!(binding.context, "Recently done detail");
    }

    #[test]
    fn persisted_start_work_collision_keeps_existing_dispatch_precedence() {
        let directory = tempfile::tempdir().expect("temporary keymap directory");
        let path = directory.path().join("keymap.json");
        std::fs::write(&path, r#"{"start_work":"secondary-shift-d"}"#)
            .expect("write prior keymap override");
        let state = KeymapState::load_from_path(path);
        let event = KeyDownEvent {
            keystroke: Keystroke::parse("secondary-shift-d").expect("Dictate parses"),
            is_held: false,
            prefer_character_input: false,
        };

        assert!(state.conflicts().iter().any(|(left, right)| {
            (*left == ActionId::StartWork && *right == ActionId::Dictate)
                || (*left == ActionId::Dictate && *right == ActionId::StartWork)
        }));
        assert!(matches_state(&event, ActionId::StartWork, &state));
        assert!(!matches_state(&event, ActionId::Dictate, &state));
    }

    #[test]
    fn switch_project_scope_discloses_new_work_exclusion_and_stays_global_for_conflicts() {
        assert_eq!(
            binding(ActionId::SwitchProject).map(|binding| binding.context),
            Some("Anywhere except while New Work is open")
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
    fn inbox_reject_and_retry_actions_keep_their_existing_defaults() {
        assert_eq!(chord(ActionId::RejectInbox), Some("x"));
        assert_eq!(chord(ActionId::RetryInbox), Some("r"));
        assert_eq!(
            binding(ActionId::RejectInbox).map(|action| action.context),
            Some("In the Inbox when a proposal can be rejected")
        );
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
            state.set(ActionId::RejectInbox, Some("j".to_owned())),
            Err("Inbox choice and navigation keys are reserved".to_owned())
        );
        assert_eq!(
            state.set(ActionId::RetryInbox, Some("x".to_owned())),
            Err("Reject proposal".to_owned())
        );

        assert_eq!(
            state.set(ActionId::RetryInbox, Some("j".to_owned())),
            Err("Inbox choice and navigation keys are reserved".to_owned())
        );
    }

    #[test]
    fn reject_and_retry_cannot_take_inbox_choice_or_navigation_keys() {
        let directory = tempfile::tempdir().expect("temporary keymap directory");
        let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

        for action in [
            ActionId::RejectInbox,
            ActionId::RetryInbox,
            ActionId::RetryStoppedRun,
        ] {
            for chord in ["1", "2", "up", "down", "j", "k"] {
                assert_eq!(
                    state.set(action, Some(chord.to_owned())),
                    Err("Inbox choice and navigation keys are reserved".to_owned()),
                    "{action:?} must not take {chord}"
                );
            }
        }

        let up = Keystroke::parse("up").expect("Up parses");
        assert_eq!(
            state.swap(
                ActionId::RejectInbox,
                "up".to_owned(),
                ActionId::AcceptInbox
            ),
            Err("Inbox choice and navigation keys are reserved".to_owned())
        );
        state
            .set(ActionId::AcceptInbox, Some("1".to_owned()))
            .expect("a non-destructive action can use a choice digit");
        assert_eq!(
            state.swap(ActionId::AcceptInbox, "x".to_owned(), ActionId::RejectInbox),
            Err("Inbox choice and navigation keys are reserved".to_owned())
        );
        assert!(inbox_local_key_conflict(ActionId::RetryInbox, &up));
        assert!(!inbox_local_key_conflict(ActionId::AcceptInbox, &up));
    }

    #[test]
    fn same_chord_is_allowed_for_mutually_exclusive_views() {
        let directory = tempfile::tempdir().expect("temporary keymap directory");
        let mut state = KeymapState::with_path(directory.path().join("keymap.json"));

        assert_eq!(state.chord(ActionId::StartWork), Some("secondary-enter"));
        assert_eq!(state.chord(ActionId::AnswerInbox), Some("secondary-enter"));
        let event = KeyDownEvent {
            keystroke: Keystroke::parse("secondary-enter").expect("Cmd+Enter parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert!(matches_state(&event, ActionId::StartWork, &state));
        assert!(matches_state(&event, ActionId::AnswerInbox, &state));
        assert!(!state.conflicts().iter().any(|(left, right)| {
            (*left == ActionId::StartWork && *right == ActionId::AnswerInbox)
                || (*left == ActionId::AnswerInbox && *right == ActionId::StartWork)
        }));
        assert!(
            state
                .set(ActionId::AnswerInbox, Some("cmd-enter".to_owned()))
                .is_ok()
        );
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
        assert!(
            state
                .swap(ActionId::AnswerInbox, "j".to_owned(), ActionId::NextInbox)
                .is_ok()
        );
        assert_eq!(state.chord(ActionId::AnswerInbox), Some("j"));
        assert_eq!(state.chord(ActionId::NextInbox), Some("secondary-enter"));
        assert_eq!(state.conflicts(), Vec::new());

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
            ActionId::StartWork,
            &state,
        ));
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
    fn swapping_a_conflict_moves_the_previous_chord_and_persists_both() {
        let directory = tempfile::tempdir().expect("temporary keymap directory");
        let path = directory.path().join("keymap.json");
        let mut state = KeymapState::with_path(path.clone());
        state
            .set(ActionId::OpenSettings, Some("secondary-p".to_owned()))
            .expect("customize the target shortcut");

        state
            .swap(
                ActionId::OpenSettings,
                "secondary-k".to_owned(),
                ActionId::OpenCommandPalette,
            )
            .expect("swap with the command palette shortcut");

        assert_eq!(state.chord(ActionId::OpenSettings), Some("secondary-k"));
        assert_eq!(
            state.chord(ActionId::OpenCommandPalette),
            Some("secondary-p")
        );
        assert_eq!(state.conflicts(), Vec::new());
        let reloaded = KeymapState::load_from_path(path);
        assert_eq!(reloaded.chord(ActionId::OpenSettings), Some("secondary-k"));
        assert_eq!(
            reloaded.chord(ActionId::OpenCommandPalette),
            Some("secondary-p")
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
}
