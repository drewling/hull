use crate::view_model::SeatRoster;
use crate::view_model::app_seat_status_for_view;
use hull_core::{ProjectListItem, SeatView};
use hull_runtime::commands::{CommandDiagnostic, CommandDiagnosticKind};
use std::collections::HashMap;

use crate::keymap::{self, ActionId, KeymapState};

const MAX_VISIBLE_SEATS: usize = 50;
const NO_PROJECT_REASON: &str = "Open a project folder first.";

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaletteCommandId {
    FocusSeatList,
    ToggleSidebar,
    OpenSelectedSeat,
    StopWork,
    NextSeatNeedingYou,
    OpenProjectSwitcher,
    OpenProject,
    OpenHull,
    OpenInbox,
    OpenSettings,
    OpenSettingsPage(crate::settings_view::SettingsPage),
    OpenAwayBriefing,
    FindInChat,
    ToggleAway,
    BrowseProjectFiles,
    OpenTerminal,
    ToggleTeamChats,
    Dictate,
    OpenRoutines,
    OpenUserModel,
    NewWork,
    StopTeam,
    SetAppearance(AppearanceChoice),
    AddMcpServer,
    CheckForUpdates,
    InstallCli,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AppearanceChoice {
    System,
    Light,
    Dark,
}

impl AppearanceChoice {
    pub(crate) fn window_appearance(self) -> Option<gpui::WindowAppearance> {
        match self {
            Self::System => None,
            Self::Light => Some(gpui::WindowAppearance::Light),
            Self::Dark => Some(gpui::WindowAppearance::Dark),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaletteResultId {
    Command(PaletteCommandId),
    PromptCommand(String),
    PromptCommandRetry,
    PromptCommandEmpty,
    PromptCommandDiagnostics,
    Project(hull_core::ProjectId),
    Seat(hull_core::SeatId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Availability {
    Available,
    Unavailable(String),
}

impl Availability {
    pub(super) fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaletteResult {
    pub id: PaletteResultId,
    pub group: String,
    pub label: String,
    pub detail: String,
    pub keywords: Vec<String>,
    pub shortcut: Option<String>,
    pub availability: Availability,
    pub(crate) diagnostic_details: Vec<PaletteDiagnosticDetail>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PaletteDiagnosticDetail {
    pub path: String,
    pub reason: String,
}

pub(crate) fn apply_keymap_shortcuts(results: &mut [PaletteResult], keymap: &KeymapState) {
    for result in results {
        let PaletteResultId::Command(command) = &result.id else {
            continue;
        };
        let action = match command {
            PaletteCommandId::ToggleSidebar => Some(ActionId::ToggleSidebar),
            PaletteCommandId::OpenHull => Some(ActionId::OpenHull),
            PaletteCommandId::OpenProjectSwitcher => Some(ActionId::SwitchProject),
            PaletteCommandId::OpenProject => Some(ActionId::OpenProjectFolder),
            PaletteCommandId::OpenInbox => Some(ActionId::OpenInbox),
            PaletteCommandId::OpenSettings => Some(ActionId::OpenSettings),
            PaletteCommandId::NewWork => Some(ActionId::NewWork),
            PaletteCommandId::StopTeam => Some(ActionId::StopTeam),
            PaletteCommandId::OpenAwayBriefing => Some(ActionId::OpenAwayBriefing),
            PaletteCommandId::FindInChat => Some(ActionId::FindInChat),
            PaletteCommandId::ToggleTeamChats => Some(ActionId::ToggleTeamChats),
            PaletteCommandId::Dictate => Some(ActionId::Dictate),
            _ => None,
        };
        if let Some(action) = action {
            result.shortcut = keymap.chord(action).map(str::to_owned);
        }
    }
}

impl PaletteResult {
    pub(super) fn new(
        id: PaletteResultId,
        group: &str,
        label: String,
        detail: String,
        keywords: &[&str],
        shortcut: Option<String>,
        availability: Availability,
    ) -> Self {
        Self {
            id,
            group: group.to_owned(),
            label,
            detail,
            keywords: keywords
                .iter()
                .map(|keyword| (*keyword).to_owned())
                .collect(),
            shortcut,
            availability,
            diagnostic_details: Vec::new(),
        }
    }
}

pub fn app_palette_results(
    snapshot: &SeatRoster,
    selected_seat_id: Option<hull_core::SeatId>,
) -> Vec<PaletteResult> {
    let selected_seat_exists =
        selected_seat_id.is_some_and(|id| snapshot.seats.iter().any(|seat| seat.seat == id));
    let selected_seat =
        selected_seat_id.and_then(|id| snapshot.seats.iter().find(|seat| seat.seat == id));
    let no_project = snapshot.project_name.is_none();
    let runtime_availability =
        if snapshot.availability == crate::view_model::RosterAvailability::Unavailable {
            Availability::Unavailable("Connect Hull to use actions".to_owned())
        } else {
            Availability::Available
        };
    let mut results = action_results(&runtime_availability, no_project);
    if !no_project {
        results.push(PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::StopTeam),
            "Actions",
            "Stop team".to_owned(),
            crate::shell::STOP_TEAM_TOOLTIP.to_owned(),
            &["stop", "cancel", "halt", "team", "seats", "interrupt"],
            keymap::chord(ActionId::StopTeam).map(str::to_owned),
            runtime_availability.clone(),
        ));
    }
    if selected_seat_exists && !no_project {
        results.insert(
            0,
            PaletteResult::new(
                PaletteResultId::Command(PaletteCommandId::OpenTerminal),
                "Actions",
                "Open Terminal in seat folder".to_owned(),
                "Run commands in the open seat's working folder".to_owned(),
                &["terminal", "shell", "console", "command line", "cli"],
                None,
                runtime_availability.clone(),
            ),
        );
        results.push(PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ToggleTeamChats),
            "Actions",
            "Toggle tiled chats".to_owned(),
            "Show every seat's chat in a grid, or return to one chat".to_owned(),
            &["tile", "tiled", "grid", "team", "chats", "layout"],
            keymap::chord(ActionId::ToggleTeamChats).map(str::to_owned),
            runtime_availability.clone(),
        ));
    }
    results.extend(project_actions());
    results.extend(navigation_actions(
        snapshot,
        selected_seat_exists,
        selected_seat,
    ));
    results.extend(
        snapshot
            .seats
            .iter()
            .enumerate()
            .map(|(index, seat)| palette_seat_result(seat, index)),
    );
    results
}

pub(crate) fn project_palette_results(projects: &[ProjectListItem]) -> Vec<PaletteResult> {
    projects
        .iter()
        .filter(|project| project.archived_at.is_none())
        .enumerate()
        .map(|(index, project)| {
            PaletteResult::new(
                PaletteResultId::Project(project.id),
                "Projects",
                project.name.clone(),
                "Open project".to_owned(),
                &["project", "switch", project.name.as_str()],
                (index < 9).then(|| format!("secondary-{}", index + 1)),
                Availability::Available,
            )
        })
        .collect()
}

pub(crate) fn append_prompt_commands(
    results: &mut Vec<PaletteResult>,
    entries: &[hull_runtime::commands::CommandEntry],
) {
    use hull_runtime::commands::CommandKind;

    let visible_count = entries
        .iter()
        .filter(|entry| matches!(entry.kind, CommandKind::Custom | CommandKind::Skill))
        .count();
    for entry in entries
        .iter()
        .filter(|entry| matches!(entry.kind, CommandKind::Custom | CommandKind::Skill))
    {
        let source = crate::command_origin::CommandOrigin::of(entry).label();
        let shadowed = crate::command_origin::other_definitions_hint(entry)
            .map(|hint| format!(" · {hint}"))
            .unwrap_or_default();
        let detail = if entry.description.trim().is_empty() {
            source.to_owned()
        } else {
            format!("{source} · {}", entry.description)
        };
        results.push(PaletteResult::new(
            PaletteResultId::PromptCommand(entry.name.clone()),
            "Commands and skills",
            format!("/{}", entry.name),
            format!("{detail}{shadowed}"),
            &[],
            None,
            Availability::Available,
        ));
    }

    if visible_count == 0 {
        results.push(PaletteResult::new(
            PaletteResultId::PromptCommandEmpty,
            "Commands and skills",
            "No commands or skills found.".to_owned(),
            "Add a project or user command or skill to see it here.".to_owned(),
            &["empty", "none"],
            None,
            Availability::Unavailable("No commands or skills found.".to_owned()),
        ));
    }
}

pub(crate) fn append_prompt_command_retry(results: &mut Vec<PaletteResult>, error: &str) {
    results.push(PaletteResult::new(
        PaletteResultId::PromptCommandRetry,
        "Commands and skills",
        "Could not load commands or skills.".to_owned(),
        error.to_owned(),
        &["retry", "reload", "commands", "skills"],
        None,
        Availability::Available,
    ));
}

pub(crate) fn append_prompt_command_diagnostics(
    results: &mut Vec<PaletteResult>,
    diagnostics: &[CommandDiagnostic],
) {
    let definition_diagnostics = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == CommandDiagnosticKind::Definition)
        .collect::<Vec<_>>();
    if definition_diagnostics.is_empty() {
        return;
    }

    let count = definition_diagnostics.len();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let diagnostic_details = definition_diagnostics
        .iter()
        .map(|diagnostic| {
            let path = home
                .as_deref()
                .and_then(|home| diagnostic.source.strip_prefix(home).ok())
                .map_or_else(
                    || diagnostic.source.display().to_string(),
                    |rest| format!("~/{}", rest.display()),
                );
            PaletteDiagnosticDetail {
                path,
                reason: diagnostic.message.clone(),
            }
        })
        .collect::<Vec<_>>();
    let details = diagnostic_details
        .iter()
        .map(|detail| format!("{}: {}", detail.path, detail.reason))
        .collect::<Vec<_>>()
        .join("\n");
    let label = if count == 1 {
        "1 definition skipped".to_owned()
    } else {
        format!("{count} definitions skipped")
    };
    let mut result = PaletteResult::new(
        PaletteResultId::PromptCommandDiagnostics,
        "Commands and skills",
        label,
        "Check the command and skill definitions.".to_owned(),
        &["malformed", "invalid", "duplicate", "shadowed"],
        None,
        Availability::Unavailable(details),
    );
    result.diagnostic_details = diagnostic_details;
    results.push(result);
}

fn action_results(runtime_availability: &Availability, no_project: bool) -> Vec<PaletteResult> {
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::NewWork),
            "Actions",
            "Open lead chat".to_owned(),
            if no_project {
                "Message Hull"
            } else {
                "Message the project lead"
            }
            .to_owned(),
            &["new", "work", "task", "composer", "lead"],
            keymap::chord(ActionId::NewWork).map(str::to_owned),
            runtime_availability.clone(),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenProjectSwitcher),
            "Projects",
            "Switch project…".to_owned(),
            "Open the Hull project and account menu".to_owned(),
            &["project switcher", "account", "menu"],
            keymap::chord(ActionId::SwitchProject).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::StopWork),
            "Actions",
            "Stop work…".to_owned(),
            "Stop the open chat's current run".to_owned(),
            &["cancel", "terminate"],
            None,
            runtime_availability.clone(),
        ),
    ]
}

fn project_actions() -> Vec<PaletteResult> {
    vec![PaletteResult::new(
        PaletteResultId::Command(PaletteCommandId::OpenProject),
        "Projects",
        "Open project folder".to_owned(),
        "Choose a project folder".to_owned(),
        &["browse", "folder", "open", "new", "project"],
        keymap::chord(ActionId::OpenProjectFolder).map(str::to_owned),
        Availability::Available,
    )]
}

fn navigation_actions(
    snapshot: &SeatRoster,
    selected_seat_exists: bool,
    selected_seat: Option<&SeatView>,
) -> Vec<PaletteResult> {
    let no_project = snapshot.project_name.is_none();
    let mut actions = palette_navigation_actions(no_project);
    actions.extend(palette_project_actions(
        snapshot,
        selected_seat_exists,
        selected_seat,
        no_project,
    ));
    actions.extend(settings_palette_actions());
    if !selected_seat_exists && !no_project {
        actions
            .retain(|item| item.id != PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat));
    }
    actions
}

fn palette_navigation_actions(no_project: bool) -> Vec<PaletteResult> {
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenHull),
            "Navigation",
            "Open Hull".to_owned(),
            "Open the Hull conversation".to_owned(),
            &["chat", "conversation", "assistant"],
            keymap::chord(ActionId::OpenHull).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenInbox),
            "Navigation",
            "Go to Inbox".to_owned(),
            "Review questions waiting for you".to_owned(),
            &["inbox", "questions", "needs you"],
            None,
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenRoutines),
            "Navigation",
            "Go to Routines".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Open this project's routines".to_owned()
            },
            &["routines", "automations", "schedule"],
            None,
            if no_project {
                Availability::Unavailable(NO_PROJECT_REASON.to_owned())
            } else {
                Availability::Available
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ToggleAway),
            "Navigation",
            "Toggle Away".to_owned(),
            "Turn Away mode on or off".to_owned(),
            &["away", "present", "back", "afk", "triage"],
            None,
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenAwayBriefing),
            "Navigation",
            "Open Away briefing".to_owned(),
            "See what happened while you were away".to_owned(),
            &["away", "briefing", "summary", "catch up"],
            keymap::chord(ActionId::OpenAwayBriefing).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenUserModel),
            "Navigation",
            "Learned".to_owned(),
            "Inspect and correct the answers Hull has learned from you".to_owned(),
            &["learned", "user model", "preferences", "corrections"],
            None,
            Availability::Available,
        ),
    ]
}

fn palette_project_actions(
    snapshot: &SeatRoster,
    selected_seat_exists: bool,
    selected_seat: Option<&SeatView>,
    no_project: bool,
) -> Vec<PaletteResult> {
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou),
            "Actions",
            "Go to next seat that needs you".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Move to the next waiting or failed seat".to_owned()
            },
            &["waiting", "failed", "attention"],
            None,
            if no_project {
                Availability::Unavailable(NO_PROJECT_REASON.to_owned())
            } else if snapshot.seats.iter().any(|seat| {
                matches!(
                    app_seat_status_for_view(seat),
                    crate::view_model::AppSeatStatus::Waiting
                        | crate::view_model::AppSeatStatus::Failed
                        | crate::view_model::AppSeatStatus::ModelUnavailable
                )
            }) {
                Availability::Available
            } else {
                Availability::Unavailable("No seat needs you".to_owned())
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::FocusSeatList),
            "Actions",
            "Focus seat list".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Return to the project seat roster".to_owned()
            },
            &["seats", "roster"],
            None,
            if no_project {
                Availability::Unavailable(NO_PROJECT_REASON.to_owned())
            } else {
                Availability::Available
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ToggleSidebar),
            "Actions",
            "Toggle sidebar".to_owned(),
            "Show or hide the seat sidebar".to_owned(),
            &["sidebar"],
            keymap::chord(ActionId::ToggleSidebar).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::FindInChat),
            "Actions",
            "Find in chat".to_owned(),
            "Search the open conversation".to_owned(),
            &["search", "transcript", "find"],
            keymap::chord(ActionId::FindInChat).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::BrowseProjectFiles),
            "Actions",
            "Browse project files".to_owned(),
            "Open the file tree for the open chat".to_owned(),
            &["files", "tree", "folder", "viewer"],
            None,
            if no_project {
                Availability::Unavailable(NO_PROJECT_REASON.to_owned())
            } else {
                Availability::Available
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::Dictate),
            "Actions",
            "Dictate".to_owned(),
            "Start or stop voice input in the open chat".to_owned(),
            &["voice", "speech", "microphone", "talk"],
            keymap::chord(ActionId::Dictate).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat),
            "Actions",
            "Open seat".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                selected_seat.map_or_else(
                    || "Selected seat".to_owned(),
                    |seat| seat.display_name.clone(),
                )
            },
            &["selected", "detail"],
            None,
            if no_project {
                Availability::Unavailable(NO_PROJECT_REASON.to_owned())
            } else if selected_seat_exists {
                Availability::Available
            } else if snapshot.availability == crate::view_model::RosterAvailability::Available
                && snapshot.seats.is_empty()
            {
                Availability::Unavailable("No seats in this project".to_owned())
            } else {
                Availability::Unavailable("Select a seat first".to_owned())
            },
        ),
    ]
}

fn settings_palette_actions() -> Vec<PaletteResult> {
    let entry = |group: &str, command, label: &str, detail: &str, keywords: &[&str]| {
        PaletteResult::new(
            PaletteResultId::Command(command),
            group,
            label.to_owned(),
            detail.to_owned(),
            keywords,
            None,
            Availability::Available,
        )
    };
    let page = |command, label: &str, detail: &str, keywords: &[&str]| {
        entry("Navigation", command, label, detail, keywords)
    };
    let action = |command, label: &str, detail: &str, keywords: &[&str]| {
        entry("Settings", command, label, detail, keywords)
    };
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenSettings),
            "Navigation",
            "Open Settings".to_owned(),
            "Change Hull preferences".to_owned(),
            &["settings", "preferences", "shortcuts"],
            keymap::chord(ActionId::OpenSettings).map(str::to_owned),
            Availability::Available,
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Shortcuts),
            "Open shortcuts",
            "View and change keyboard shortcuts",
            &["shortcuts", "keymap", "settings"],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Providers),
            "Settings: Providers",
            "Connect providers and choose models",
            &[
                "settings",
                "providers",
                "models",
                "api key",
                "login",
                "account",
            ],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::BetaFeatures),
            "Settings: Beta features",
            "Check availability of Connected computers and Android companion",
            &[
                "settings",
                "beta",
                "connected computers",
                "android companion",
            ],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Learned),
            "Settings: Learned",
            "Review and correct what Hull has learned",
            &["settings", "learned", "memory", "preferences"],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Instructions),
            "Settings: Instructions",
            "Edit the instructions every agent follows",
            &[
                "settings",
                "instructions",
                "system prompt",
                "prompt",
                "rules",
            ],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::General),
            "Settings: General",
            "Busy seat messages, dictation and this Mac",
            &[
                "settings",
                "general",
                "input",
                "steer",
                "queue",
                "voice",
                "dictation",
                "microphone",
                "speech",
            ],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Skills),
            "Settings: Skills",
            "Browse and manage skills",
            &["settings", "skills", "commands"],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Mcp),
            "Settings: MCP servers",
            "Manage MCP servers",
            &["settings", "mcp", "servers", "connectors"],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::WebSearch),
            "Settings: Web search",
            "Web search keys",
            &["settings", "tools", "web search", "api key"],
        ),
        page(
            PaletteCommandId::OpenSettingsPage(crate::settings_view::SettingsPage::Appearance),
            "Settings: Appearance",
            "Theme and display options",
            &[
                "settings",
                "appearance",
                "theme",
                "dark",
                "light",
                "contrast",
                "transparency",
                "icon",
            ],
        ),
        action(
            PaletteCommandId::SetAppearance(AppearanceChoice::Light),
            "Appearance: Light",
            "Use the light theme",
            &["appearance", "theme", "light", "mode"],
        ),
        action(
            PaletteCommandId::SetAppearance(AppearanceChoice::Dark),
            "Appearance: Dark",
            "Use the dark theme",
            &["appearance", "theme", "dark", "mode", "night"],
        ),
        action(
            PaletteCommandId::SetAppearance(AppearanceChoice::System),
            "Appearance: Match System",
            "Follow the macOS appearance",
            &["appearance", "theme", "system", "auto", "mode"],
        ),
        action(
            PaletteCommandId::CheckForUpdates,
            "Check for Updates",
            "Look for a newer Hull release",
            &["update", "upgrade", "release", "version", "about"],
        ),
        action(
            PaletteCommandId::InstallCli,
            "Install Command Line Tool",
            "Run hull from the terminal",
            &["cli", "terminal", "command line", "install", "shell"],
        ),
        action(
            PaletteCommandId::AddMcpServer,
            "Add MCP Server",
            "Connect a stdio or Streamable HTTP server",
            &["mcp", "server", "add", "connector", "tools"],
        ),
    ]
}

fn palette_seat_result(seat: &SeatView, index: usize) -> PaletteResult {
    let pod = seat.pod.as_ref().map(|pod| pod.name.as_str());
    let (age, _) =
        crate::view_model::format_last_activity(seat.last_activity, hull_core::Timestamp::now());
    let detail = [
        Some(app_seat_status_for_view(seat).label()),
        pod,
        nonempty(&age),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    PaletteResult::new(
        PaletteResultId::Seat(seat.seat),
        "Seats",
        seat.display_name.clone(),
        detail,
        &[
            seat.display_name.as_str(),
            app_seat_status_for_view(seat).label(),
            pod.unwrap_or(""),
        ],
        (index < 9).then(|| format!("secondary-alt-{}", index + 1)),
        Availability::Available,
    )
}

fn nonempty(value: &str) -> Option<&str> {
    (!value.trim().is_empty()).then_some(value)
}

pub fn rank_results(items: &[PaletteResult], query: &str) -> Vec<PaletteResult> {
    let words = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if words.is_empty() {
        return items.to_vec();
    }

    let command_query = query.to_lowercase();
    let mut scored = items
        .iter()
        .enumerate()
        .filter_map(|(order, item)| {
            let direct_command_query = if let PaletteResultId::PromptCommand(name) = &item.id {
                query
                    .trim()
                    .strip_prefix('/')
                    .and_then(|query| query.strip_prefix(name))
                    .is_some_and(|suffix| {
                        suffix.is_empty() || suffix.starts_with(char::is_whitespace)
                    })
            } else {
                false
            };
            let label = item.label.to_lowercase();
            let detail = item.detail.to_lowercase();
            let score = if direct_command_query {
                1_000
            } else if let PaletteResultId::PromptCommand(name) = &item.id {
                crate::command_origin::command_score(name, &detail, &command_query)?
            } else {
                words.iter().try_fold(0, |total, word| {
                    let label_tier = if label == *word {
                        Some(5)
                    } else if label.starts_with(word) {
                        Some(4)
                    } else if label
                        .split(|character: char| !character.is_alphanumeric())
                        .any(|part| part.starts_with(word))
                    {
                        Some(3)
                    } else if label.contains(word) {
                        Some(2)
                    } else if detail.contains(word)
                        || item.keywords.iter().any(|keyword| {
                            let keyword = keyword.to_lowercase();
                            keyword == *word || keyword.starts_with(word) || keyword.contains(word)
                        })
                    {
                        Some(1)
                    } else {
                        None
                    }?;
                    Some(total + label_tier * 100)
                })?
            };
            Some((
                !item.availability.is_available(),
                order,
                score,
                item.clone(),
            ))
        })
        .collect::<Vec<_>>();
    let mut group_scores = HashMap::<String, (i32, usize)>::new();
    for (_, order, score, item) in &scored {
        group_scores
            .entry(item.group.clone())
            .and_modify(|best| {
                if *score > best.0 {
                    *best = (*score, *order);
                }
            })
            .or_insert((*score, *order));
    }
    let mut ranked_groups = group_scores.into_iter().collect::<Vec<_>>();
    ranked_groups.sort_by(
        |(_, (left_score, left_order)), (_, (right_score, right_order))| {
            right_score
                .cmp(left_score)
                .then_with(|| left_order.cmp(right_order))
        },
    );
    let group_rank = ranked_groups
        .into_iter()
        .enumerate()
        .map(|(rank, (group, _))| (group, rank))
        .collect::<HashMap<_, _>>();
    scored.sort_by(
        |(left_unavailable, left_order, left_score, left),
         (right_unavailable, right_order, right_score, right)| {
            group_rank[&left.group]
                .cmp(&group_rank[&right.group])
                .then_with(|| left_unavailable.cmp(right_unavailable))
                .then_with(|| right_score.cmp(left_score))
                .then_with(|| left_order.cmp(right_order))
                .then_with(|| left.id.cmp(&right.id))
        },
    );
    scored.into_iter().map(|(_, _, _, result)| result).collect()
}

pub(super) fn visible_results(
    items: &[PaletteResult],
    query: &str,
    recent_seats: &[hull_core::SeatId],
) -> Vec<PaletteResult> {
    if query.trim().is_empty() {
        let priority = [
            PaletteCommandId::OpenTerminal,
            PaletteCommandId::OpenProject,
            PaletteCommandId::OpenInbox,
            PaletteCommandId::OpenSettings,
            PaletteCommandId::ToggleSidebar,
        ];
        // The common actions lead; every other available action follows, so all are discoverable.
        let mut defaults = priority
            .iter()
            .filter_map(|id| {
                items.iter().find(|item| {
                    item.id == PaletteResultId::Command(*id) && item.availability.is_available()
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        if !defaults.is_empty() {
            defaults.extend(
                items
                    .iter()
                    .filter(|item| {
                        matches!(item.id, PaletteResultId::Command(id) if !priority.contains(&id))
                            && item.availability.is_available()
                    })
                    .cloned(),
            );
        }
        if defaults.is_empty() {
            let mut results = items
                .iter()
                .filter(|item| item.availability.is_available())
                .take(5)
                .cloned()
                .collect::<Vec<_>>();
            append_registry_status_rows(&mut results, items);
            return results;
        }
        let mut results = defaults;
        let recent = recent_seats
            .iter()
            .filter_map(|id| {
                items
                    .iter()
                    .find(|item| item.id == PaletteResultId::Seat(*id))
            })
            .cloned()
            .collect::<Vec<_>>();
        results.extend(recent.into_iter().map(|mut item| {
            "Seats".clone_into(&mut item.group);
            item
        }));
        append_registry_status_rows(&mut results, items);
        return results;
    }

    let mut results = rank_results(items, query);
    if is_no_project(items)
        && let Some(open_folder) = results
            .iter()
            .position(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
        && let Some(first_unavailable) = results
            .iter()
            .position(|item| !item.availability.is_available())
        && open_folder > first_unavailable
    {
        let item = results.remove(open_folder);
        results.insert(first_unavailable, item);
    }
    if results.is_empty() {
        return results;
    }
    append_registry_status_rows(&mut results, items);
    results
}

fn is_no_project(items: &[PaletteResult]) -> bool {
    items.iter().any(|item| {
        item.id == PaletteResultId::Command(PaletteCommandId::BrowseProjectFiles)
            && matches!(
                &item.availability,
                Availability::Unavailable(reason) if reason == NO_PROJECT_REASON
            )
    })
}

fn append_registry_status_rows(results: &mut Vec<PaletteResult>, items: &[PaletteResult]) {
    for item in items.iter().filter(|item| {
        matches!(
            &item.id,
            PaletteResultId::PromptCommandRetry
                | PaletteResultId::PromptCommandEmpty
                | PaletteResultId::PromptCommandDiagnostics
        )
    }) {
        if !results.iter().any(|visible| visible.id == item.id) {
            results.push(item.clone());
        }
    }
}

pub(super) fn cap_seat_results(mut results: Vec<PaletteResult>) -> (Vec<PaletteResult>, usize) {
    let mut visible_seats = 0;
    let mut overflow = 0;
    results.retain(|result| {
        if matches!(&result.id, PaletteResultId::Seat(_)) {
            visible_seats += 1;
            if visible_seats > MAX_VISIBLE_SEATS {
                overflow += 1;
                return false;
            }
        }
        true
    });
    (results, overflow)
}
