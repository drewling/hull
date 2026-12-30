use Context::{Implied, Shown};
use gpui::{KeyDownEvent, KeybindingKeystroke, Keystroke, OperatingSystem};
use gpui_component::kbd::Kbd;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const MAX_KEYMAP_CHORD_CHARS: usize = 64;
/// The global Quick Entry shortcut works outside Hull, so any key it takes is lost in Hull too.
const ANY_APP_CONTEXT: &str = "Works in any app while Hull is running";

gpui::actions!(
    hull_keymap,
    [
        OpenSettings,
        OpenVoiceSettings,
        FindInChat,
        OpenCommandPalette,
        OpenHull,
        ToggleSidebar,
        SwitchProject,
        NewWork,
        StopTeam,
        ToggleTeamChats,
        ZoomIn,
        ZoomOut,
        ResetZoom
    ]
);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ActionId {
    OpenCommandPalette,
    OpenHull,
    ToggleSidebar,
    OpenSettings,
    OpenProjectFolder,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    QuickEntry,
    SwitchProject,
    NewWork,
    StopTeam,
    Dictate,
    AcceptInbox,
    AnswerInbox,
    NextInbox,
    PreviousInbox,
    RetryInbox,
    OpenInbox,
    OpenAwayBriefing,
    FindInChat,
    InterruptQueue,
    ToggleTeamChats,
    NextProjectHomeRow,
    PreviousProjectHomeRow,
    OpenProjectHomeRow,
}

impl ActionId {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::OpenCommandPalette => "open_command_palette",
            Self::OpenHull => "open_hull",
            Self::ToggleSidebar => "toggle_sidebar",
            Self::OpenSettings => "open_settings",
            Self::OpenProjectFolder => "open_project_folder",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ResetZoom => "reset_zoom",
            Self::QuickEntry => "quick_entry",
            Self::SwitchProject => "switch_project",
            Self::NewWork => "new_work",
            Self::StopTeam => "stop_team",
            Self::Dictate => "dictate",
            Self::AcceptInbox => "accept_inbox",
            Self::AnswerInbox => "answer_inbox",
            Self::NextInbox => "next_inbox",
            Self::PreviousInbox => "previous_inbox",
            Self::RetryInbox => "retry_inbox",
            Self::OpenInbox => "open_inbox",
            Self::OpenAwayBriefing => "open_away_briefing",
            Self::FindInChat => "find_in_chat",
            Self::InterruptQueue => "interrupt_queue",
            Self::ToggleTeamChats => "toggle_team_chats",
            Self::NextProjectHomeRow => "next_project_home_row",
            Self::PreviousProjectHomeRow => "previous_project_home_row",
            Self::OpenProjectHomeRow => "open_project_home_row",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ActionBinding {
    pub id: ActionId,
    pub label: &'static str,
    pub section: &'static str,
    pub chord: &'static str,
    pub context: Context,
}

/// Where a binding acts. Conflicts compare the text; Settings adds it under the name only when it
/// says more than the section and the name already do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Context {
    Implied(&'static str),
    Shown(&'static str),
}

impl Context {
    fn text(self) -> &'static str {
        match self {
            Self::Implied(text) | Self::Shown(text) => text,
        }
    }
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
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::OpenHull,
        label: "Open Hull chat",
        section: "Navigation",
        chord: "secondary-shift-h",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::ToggleSidebar,
        label: "Toggle sidebar",
        section: "General",
        chord: "secondary-\\",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::OpenSettings,
        label: "Settings",
        section: "General",
        chord: "secondary-,",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::OpenProjectFolder,
        label: "Open project folder",
        section: "General",
        chord: "secondary-o",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::ZoomIn,
        label: "Zoom in",
        section: "General",
        chord: "secondary-+",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::ZoomOut,
        label: "Zoom out",
        section: "General",
        chord: "secondary--",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::ResetZoom,
        label: "Actual size",
        section: "General",
        chord: "secondary-0",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::QuickEntry,
        label: "Quick Entry from any app",
        section: if cfg!(windows) {
            "Anywhere on Windows"
        } else {
            "Anywhere on your Mac"
        },
        chord: if cfg!(windows) {
            "cmd-ctrl-alt-shift-h"
        } else {
            "secondary-ctrl-alt-shift-h"
        },
        context: Shown(ANY_APP_CONTEXT),
    },
    ActionBinding {
        id: ActionId::NewWork,
        label: "Open lead chat",
        section: "Work",
        chord: "secondary-n",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::StopTeam,
        label: "Stop team",
        section: "Work",
        chord: "secondary-.",
        context: Shown("While a seat in the open project is running"),
    },
    ActionBinding {
        id: ActionId::Dictate,
        label: "Dictate",
        section: "Composer",
        chord: "secondary-shift-d",
        context: Implied("Composer focused"),
    },
    ActionBinding {
        id: ActionId::AcceptInbox,
        label: "Accept",
        section: "Inbox",
        chord: "enter",
        context: Implied("In the Inbox"),
    },
    ActionBinding {
        id: ActionId::AnswerInbox,
        label: "Answer selected question",
        section: "Inbox",
        chord: "secondary-enter",
        context: Implied("Selected Inbox question"),
    },
    ActionBinding {
        id: ActionId::NextInbox,
        label: "Next",
        section: "Inbox",
        chord: "j",
        context: Implied("In the Inbox"),
    },
    ActionBinding {
        id: ActionId::PreviousInbox,
        label: "Previous",
        section: "Inbox",
        chord: "k",
        context: Implied("In the Inbox"),
    },
    ActionBinding {
        id: ActionId::RetryInbox,
        label: "Retry",
        section: "Inbox",
        chord: "r",
        context: Shown("In the Inbox when retry is available"),
    },
    ActionBinding {
        id: ActionId::OpenInbox,
        label: "Open Inbox",
        section: "Inbox",
        chord: "secondary-i",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::OpenAwayBriefing,
        label: "Open Away briefing",
        section: "Navigation",
        chord: "f1",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::SwitchProject,
        label: "Switch project",
        section: "Navigation",
        chord: "secondary-shift-o",
        context: Implied("Anywhere"),
    },
    ActionBinding {
        id: ActionId::FindInChat,
        label: "Find in chat",
        section: "Chat",
        chord: "secondary-f",
        context: Implied("In a chat"),
    },
    ActionBinding {
        id: ActionId::InterruptQueue,
        label: "Interrupt the turn and continue the queue",
        section: "Chat",
        chord: "ctrl-enter",
        context: Shown("In a chat with a queued message"),
    },
    ActionBinding {
        id: ActionId::ToggleTeamChats,
        label: "Toggle tiled chats",
        section: "Chat",
        chord: "secondary-shift-t",
        context: Shown("In a project seat"),
    },
    ActionBinding {
        id: ActionId::NextProjectHomeRow,
        label: "Next",
        section: "Project Home",
        chord: "j",
        context: Implied("Project Home"),
    },
    ActionBinding {
        id: ActionId::PreviousProjectHomeRow,
        label: "Previous",
        section: "Project Home",
        chord: "k",
        context: Implied("Project Home"),
    },
    ActionBinding {
        id: ActionId::OpenProjectHomeRow,
        label: "Open selected",
        section: "Project Home",
        chord: "enter",
        context: Implied("Project Home row selected"),
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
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

    pub(crate) fn load(data_dir: Option<&Path>) -> Self {
        Self::load_from_path(data_dir.map_or_else(keymap_path, |root| root.join("keymap.json")))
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
                    .filter(|(key, chord)| {
                        !ACTION_BINDINGS.iter().any(|item| item.id.key() == key)
                            || chord.as_ref().is_none_or(|chord| {
                                chord.chars().count() <= MAX_KEYMAP_CHORD_CHARS
                                    && !parse_chord(chord)
                                        .is_ok_and(|parsed| text_edit_chord(&parsed))
                            })
                    })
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

    pub(crate) fn matches_disk(&self, contents: Option<&[u8]>) -> bool {
        if self.file_error_line.is_some() {
            return false;
        }
        match contents {
            Some(contents) => serde_json::from_slice::<BTreeMap<String, Option<String>>>(contents)
                .is_ok_and(|disk| disk == self.overrides),
            None => self.overrides.is_empty(),
        }
    }

    pub(crate) fn validate(&self, id: ActionId, chord: Option<&str>) -> Result<(), String> {
        if let Some(chord) = chord {
            let parsed_chord =
                parse_chord(chord).map_err(|_| "That key combination cannot be used".to_owned())?;
            if inbox_local_key_conflict(id, &parsed_chord) {
                return Err("Inbox choice and navigation keys are reserved".to_owned());
            }
            if text_edit_chord(&parsed_chord) {
                return Err(
                    "Reserved for text editing (select all, copy, paste, cut, undo)".to_owned(),
                );
            }
            if let Some(conflict) = self.conflicting_action(id, &parsed_chord) {
                let conflict = binding(conflict).map_or("Unknown action", |item| item.label);
                return Err(conflict.to_owned());
            }
        }
        Ok(())
    }

    pub(crate) fn set(&mut self, id: ActionId, chord: Option<String>) -> Result<(), String> {
        self.validate(id, chord.as_deref())?;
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
                && binding(id).is_some_and(|target| {
                    contexts_overlap(item.context.text(), target.context.text())
                })
                && self
                    .chord(item.id)
                    .and_then(|existing| parse_chord(existing).ok())
                    .as_ref()
                    == Some(chord))
            .then_some(item.id)
        })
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
                if contexts_overlap(first.context.text(), second.context.text())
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
        let parent = self
            .file_path
            .parent()
            .ok_or_else(|| "Keymap path has no parent directory".to_owned())?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        match fs::read_to_string(&self.file_path) {
            Ok(content) => {
                serde_json::from_str::<BTreeMap<String, Option<String>>>(&content).map_err(
                    |_| "The existing keymap is unreadable and was left unchanged.".to_owned(),
                )?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(
                    "The existing keymap could not be read and was left unchanged.".to_owned(),
                );
            }
        }
        let content =
            serde_json::to_string_pretty(&self.overrides).map_err(|error| error.to_string())?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        writeln!(temporary, "{content}").map_err(|error| error.to_string())?;
        temporary
            .persist(&self.file_path)
            .map_err(|error| error.to_string())?;
        self.file_error_line = None;
        Ok(())
    }
}

fn text_edit_chord(chord: &Keystroke) -> bool {
    let modifiers = &chord.modifiers;
    (modifiers.platform || modifiers.control)
        && !modifiers.alt
        && !modifiers.shift
        && matches!(chord.key.as_str(), "a" | "c" | "v" | "x" | "z")
}

fn inbox_local_key_conflict(id: ActionId, chord: &Keystroke) -> bool {
    id == ActionId::RetryInbox
        && ["1", "2", "up", "down", "j", "k"]
            .iter()
            .filter_map(|key| parse_chord(key).ok())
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
        "Selected Inbox question" | "Selected seat" | "In the Inbox"
    )
}

fn context_is_global(context: &str) -> bool {
    context == "Anywhere" || context == ANY_APP_CONTEXT || context.starts_with("Anywhere except ")
}

fn context_contains(parent: &str, child: &str) -> bool {
    parent == "In the Inbox"
        && matches!(
            child,
            "Selected Inbox question"
                | "In the Inbox when retry is available"
                | "In the Inbox when a stopped run can be retried"
        )
}

fn chords_match(left: &str, right: &str) -> bool {
    parse_chord(left)
        .ok()
        .zip(parse_chord(right).ok())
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
    let Some(action_context) = binding(id).map(|binding| binding.context.text()) else {
        return false;
    };
    !ACTION_BINDINGS
        .iter()
        .take_while(|candidate| candidate.id != id)
        .any(|candidate| {
            contexts_overlap(candidate.context.text(), action_context)
                && state
                    .chord(candidate.id)
                    .is_some_and(|candidate_chord| chords_match(candidate_chord, chord))
        })
}

fn matches_chord(event: &KeyDownEvent, chord: Option<&str>) -> bool {
    chord
        .and_then(|chord| parse_chord(chord).ok())
        .map(KeybindingKeystroke::from_keystroke)
        .is_some_and(|target| event.keystroke.should_match(&target))
}

pub(crate) fn display_state_chord(id: ActionId, state: &KeymapState) -> Option<String> {
    format_chord(state.chord(id)?)
}

/// Parses a stored chord such as `cmd-k`; GPUI's `Keystroke::parse` now only takes `'static` text.
pub(crate) fn parse_chord(chord: &str) -> Result<Keystroke, gpui::InvalidKeystrokeError> {
    let os = if cfg!(windows) {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Mac
    };
    Keystroke::parse_with_os(chord, os)
}

pub(crate) fn format_chord(chord: &str) -> Option<String> {
    parse_chord(chord).ok().map(|stroke| {
        let formatted = Kbd::format(&stroke);
        if chord.ends_with('\\') {
            formatted
                .strip_suffix('|')
                .map_or(formatted.clone(), |prefix| format!("{prefix}\\"))
        } else {
            formatted
        }
    })
}

/// A chord spelled out for screen readers, which would otherwise read compact modifier symbols
/// unreliably. Modifier names follow the host operating system.
pub(crate) fn spoken_chord(stroke: &Keystroke) -> String {
    let held = stroke.modifiers;
    let mut words = Vec::new();
    for (on, name) in [
        (held.control, "Control"),
        (held.alt, if cfg!(windows) { "Alt" } else { "Option" }),
        (held.shift, "Shift"),
        (
            held.platform,
            if cfg!(windows) { "Windows" } else { "Command" },
        ),
    ] {
        if on {
            words.push(name.to_owned());
        }
    }
    let key = Kbd::format(&Keystroke {
        modifiers: gpui::Modifiers::default(),
        ..stroke.clone()
    });
    words.push(key);
    words.join(" ")
}

#[cfg(test)]
mod tests;
