use crate::fixtures::{AppSeat, AppSnapshot};
use crate::seat_view::{ControlActionState, ControlPresentation};
use hull_runtime::commands::{CommandDiagnostic, CommandDiagnosticKind};
use std::{collections::HashMap, ops::Range};

use crate::keymap::{self, ActionId, KeymapState};

const MAX_VISIBLE_SEATS: usize = 50;
const MIN_PROMPT_COMMAND_MATCH_SCORE: i32 = 200;
const NO_PROJECT_REASON: &str = "Open a project folder first.";

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaletteCommandId {
    FocusSeatList,
    ToggleSidebar,
    OpenSelectedSeat,
    TakeControl,
    HandBackControl,
    PauseDelivery,
    ResumeDelivery,
    StopWork,
    NextSeatNeedingYou,
    OpenProjectSwitcher,
    OpenProject,
    ClearSearch,
    OpenHull,
    OpenInbox,
    OpenSettings,
    OpenShortcuts,
    OpenRoutines,
    OpenUserModel,
    NewWork,
    ScheduleWork,
    StartWork,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaletteResultId {
    Command(PaletteCommandId),
    PromptCommand(String),
    PromptCommandRetry,
    PromptCommandEmpty,
    PromptCommandDiagnostics,
    Seat(String),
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
            PaletteCommandId::OpenProjectSwitcher => Some(ActionId::SwitchProject),
            PaletteCommandId::TakeControl | PaletteCommandId::HandBackControl => {
                Some(ActionId::SeatControl)
            }
            PaletteCommandId::OpenInbox => Some(ActionId::OpenInbox),
            PaletteCommandId::OpenSettings | PaletteCommandId::OpenShortcuts => {
                Some(ActionId::OpenSettings)
            }
            PaletteCommandId::NewWork => Some(ActionId::NewWork),
            PaletteCommandId::ScheduleWork => Some(ActionId::ScheduleWork),
            PaletteCommandId::StartWork => Some(ActionId::StartWork),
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
    snapshot: &AppSnapshot,
    selected_seat_id: Option<&str>,
    start_work_reason: Option<&str>,
) -> Vec<PaletteResult> {
    app_palette_results_with_control(snapshot, selected_seat_id, start_work_reason, None)
}

pub(crate) fn app_palette_results_with_control(
    snapshot: &AppSnapshot,
    selected_seat_id: Option<&str>,
    start_work_reason: Option<&str>,
    control_state: Option<ControlActionState>,
) -> Vec<PaletteResult> {
    let selected_seat_exists =
        selected_seat_id.is_some_and(|id| snapshot.seats.iter().any(|seat| seat.id == id));
    let selected_seat =
        selected_seat_id.and_then(|id| snapshot.seats.iter().find(|seat| seat.id == id));
    let no_project = snapshot.screen == crate::fixtures::AppScreen::NoProject;
    let no_seat = Availability::Unavailable(if no_project {
        NO_PROJECT_REASON.to_owned()
    } else if snapshot.screen == crate::fixtures::AppScreen::NoSeats {
        "No seats in this project".to_owned()
    } else {
        "Select a seat first".to_owned()
    });
    let runtime_unavailable = Availability::Unavailable(if no_project {
        NO_PROJECT_REASON.to_owned()
    } else {
        "Connect Hull to use actions".to_owned()
    });
    let disconnected = snapshot.screen == crate::fixtures::AppScreen::Disconnected;
    let mut results = control_actions(
        selected_seat,
        &no_seat,
        &runtime_unavailable,
        disconnected,
        no_project,
        control_state,
    );
    results.extend(project_actions());
    results.extend(navigation_actions(
        snapshot,
        selected_seat_exists,
        selected_seat,
    ));
    results.extend(work_actions(start_work_reason, no_project));
    results.extend(snapshot.seats.iter().map(palette_seat_result));
    results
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
        let source = match (entry.kind, entry.scope) {
            (CommandKind::Custom, Some(hull_runtime::commands::CommandScope::Project)) => {
                "Project command"
            }
            (CommandKind::Custom, Some(hull_runtime::commands::CommandScope::User)) => {
                "User command"
            }
            (CommandKind::Skill, Some(hull_runtime::commands::CommandScope::Project)) => {
                "Project skill"
            }
            (CommandKind::Skill, Some(hull_runtime::commands::CommandScope::User)) => "User skill",
            _ => "Prompt command",
        };
        let shadowed_count = entry.shadowed_sources.len();
        let shadowed = match shadowed_count {
            0 => String::new(),
            1 => " · Also defined in 1 other place".to_owned(),
            count => format!(" · Also defined in {count} other places"),
        };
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

fn home_relative(path: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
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
    let diagnostic_details = definition_diagnostics
        .iter()
        .map(|diagnostic| PaletteDiagnosticDetail {
            path: home_relative(&diagnostic.source),
            reason: diagnostic.message.clone(),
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

fn work_actions(start_work_reason: Option<&str>, no_project: bool) -> Vec<PaletteResult> {
    let project_unavailable = || Availability::Unavailable(NO_PROJECT_REASON.to_owned());
    let gated_availability = || {
        if no_project {
            project_unavailable()
        } else {
            start_work_reason.map_or(Availability::Available, |reason| {
                Availability::Unavailable(reason.to_owned())
            })
        }
    };
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::NewWork),
            "Actions",
            "New work".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Open the composer for this project".to_owned()
            },
            &["new", "work", "task", "composer"],
            keymap::chord(ActionId::NewWork).map(str::to_owned),
            if no_project {
                project_unavailable()
            } else {
                Availability::Available
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ScheduleWork),
            "Actions",
            "Schedule work as a routine".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                start_work_reason.map_or_else(
                    || "Create a routine from this ask".to_owned(),
                    str::to_owned,
                )
            },
            &["schedule", "routine", "automation", "recurring"],
            keymap::chord(ActionId::ScheduleWork).map(str::to_owned),
            gated_availability(),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::StartWork),
            "Actions",
            "Start".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                start_work_reason
                    .unwrap_or("Start the current ask")
                    .to_owned()
            },
            &["start", "run", "submit", "send"],
            keymap::chord(ActionId::StartWork).map(str::to_owned),
            gated_availability(),
        ),
    ]
}

fn control_actions(
    selected_seat: Option<&AppSeat>,
    no_seat: &Availability,
    runtime_unavailable: &Availability,
    disconnected: bool,
    no_project: bool,
    control_state: Option<ControlActionState>,
) -> Vec<PaletteResult> {
    let project_unavailable = || Availability::Unavailable(NO_PROJECT_REASON.to_owned());
    vec![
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
            PaletteResultId::Command(PaletteCommandId::TakeControl),
            "Actions",
            "Take control".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                selected_seat.map_or_else(
                    || "Select a seat first".to_owned(),
                    |seat| seat.name.clone(),
                )
            },
            &["control", "take over"],
            keymap::chord(ActionId::SeatControl).map(str::to_owned),
            if no_project {
                project_unavailable()
            } else {
                take_control_availability(selected_seat, no_seat, disconnected, control_state)
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::HandBackControl),
            "Actions",
            "Hand back control".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Return control to the agent".to_owned()
            },
            &["release", "control"],
            keymap::chord(ActionId::SeatControl).map(str::to_owned),
            if no_project {
                project_unavailable()
            } else {
                hand_back_control_availability(selected_seat, no_seat, control_state)
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::PauseDelivery),
            "Actions",
            "Pause automatic delivery".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Pause new work for this project".to_owned()
            },
            &["hold", "stop sending"],
            None,
            if no_project {
                project_unavailable()
            } else {
                runtime_unavailable.to_owned()
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ResumeDelivery),
            "Actions",
            "Resume automatic delivery".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Resume queued work for this project".to_owned()
            },
            &["continue", "unpause"],
            None,
            if no_project {
                project_unavailable()
            } else {
                runtime_unavailable.to_owned()
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::StopWork),
            "Actions",
            "Stop work…".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                "Stop project work after confirmation".to_owned()
            },
            &["cancel", "terminate"],
            None,
            if no_project {
                project_unavailable()
            } else {
                runtime_unavailable.clone()
            },
        ),
    ]
}

fn take_control_availability(
    selected_seat: Option<&AppSeat>,
    no_seat: &Availability,
    disconnected: bool,
    control_state: Option<ControlActionState>,
) -> Availability {
    match selected_seat.map(|seat| seat.status) {
        None => no_seat.to_owned(),
        Some(crate::fixtures::AppSeatStatus::Stale) => Availability::Unavailable(if disconnected {
            "Hull is disconnected".to_owned()
        } else {
            "Seat is offline".to_owned()
        }),
        Some(crate::fixtures::AppSeatStatus::Human) => {
            Availability::Unavailable("You already have control".to_owned())
        }
        Some(_) if disconnected => Availability::Unavailable("Hull is disconnected".to_owned()),
        Some(_) => match control_state {
            Some(state) if state.can_take_control => Availability::Available,
            Some(state) if state.presentation == ControlPresentation::TakingControl => {
                Availability::Unavailable("Control request is in progress".to_owned())
            }
            Some(state) if state.presentation == ControlPresentation::YouHaveControl => {
                Availability::Unavailable("You already have control".to_owned())
            }
            Some(state) if state.presentation == ControlPresentation::HandingBack => {
                Availability::Unavailable("Handing back control".to_owned())
            }
            Some(_) => {
                Availability::Unavailable("Seat control is not available right now".to_owned())
            }
            None => Availability::Unavailable("Open this seat first".to_owned()),
        },
    }
}

fn hand_back_control_availability(
    selected_seat: Option<&AppSeat>,
    no_seat: &Availability,
    control_state: Option<ControlActionState>,
) -> Availability {
    if selected_seat.is_none() {
        return no_seat.to_owned();
    }
    match control_state {
        Some(state) if state.can_hand_back_control => Availability::Available,
        Some(state) if state.presentation == ControlPresentation::TakingControl => {
            Availability::Unavailable("You don't have control yet".to_owned())
        }
        Some(state) if state.presentation == ControlPresentation::HandingBack => {
            Availability::Unavailable("Handing back control".to_owned())
        }
        Some(_) => Availability::Unavailable("You don't have control".to_owned()),
        None => Availability::Unavailable("Seat control is not available right now".to_owned()),
    }
}

fn project_actions() -> Vec<PaletteResult> {
    vec![PaletteResult::new(
        PaletteResultId::Command(PaletteCommandId::OpenProject),
        "Projects",
        "Open folder".to_owned(),
        "Choose a project folder".to_owned(),
        &["browse", "folder", "open", "new", "project"],
        None,
        Availability::Available,
    )]
}

fn navigation_actions(
    snapshot: &AppSnapshot,
    selected_seat_exists: bool,
    selected_seat: Option<&AppSeat>,
) -> Vec<PaletteResult> {
    let no_project = snapshot.screen == crate::fixtures::AppScreen::NoProject;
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
            None,
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenInbox),
            "Navigation",
            "Open Inbox".to_owned(),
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
            PaletteResultId::Command(PaletteCommandId::OpenUserModel),
            "Navigation",
            "What Hull has learned".to_owned(),
            "Inspect and correct the answers Hull has learned from you".to_owned(),
            &["learned", "user model", "preferences", "corrections"],
            None,
            Availability::Available,
        ),
    ]
}

fn palette_project_actions(
    snapshot: &AppSnapshot,
    selected_seat_exists: bool,
    selected_seat: Option<&AppSeat>,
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
                    seat.status,
                    crate::fixtures::AppSeatStatus::Waiting
                        | crate::fixtures::AppSeatStatus::Failed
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
            PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat),
            "Actions",
            "Open seat".to_owned(),
            if no_project {
                NO_PROJECT_REASON.to_owned()
            } else {
                selected_seat.map_or_else(|| "Selected seat".to_owned(), |seat| seat.name.clone())
            },
            &["selected", "detail"],
            None,
            if no_project {
                Availability::Unavailable(NO_PROJECT_REASON.to_owned())
            } else if selected_seat_exists {
                Availability::Available
            } else if snapshot.screen == crate::fixtures::AppScreen::NoSeats {
                Availability::Unavailable("No seats in this project".to_owned())
            } else {
                Availability::Unavailable("Select a seat first".to_owned())
            },
        ),
    ]
}

fn settings_palette_actions() -> [PaletteResult; 2] {
    [
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenSettings),
            "Navigation",
            "Open settings".to_owned(),
            "Change Hull preferences".to_owned(),
            &["settings", "preferences", "shortcuts"],
            keymap::chord(ActionId::OpenSettings).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenShortcuts),
            "Navigation",
            "Open shortcuts".to_owned(),
            "View and change keyboard shortcuts".to_owned(),
            &["shortcuts", "keymap", "settings"],
            keymap::chord(ActionId::OpenSettings).map(str::to_owned),
            Availability::Available,
        ),
    ]
}

fn palette_seat_result(seat: &AppSeat) -> PaletteResult {
    let detail = [
        Some(seat.status.label()),
        seat.pod.as_deref(),
        nonempty(&seat.age),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    PaletteResult::new(
        PaletteResultId::Seat(seat.id.clone()),
        "Seats",
        seat.name.clone(),
        detail,
        &[
            seat.name.as_str(),
            seat.status.label(),
            seat.pod.as_deref().unwrap_or(""),
        ],
        None,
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
            let score = direct_command_query.then_some(1_000).or_else(|| {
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
                })
            })?;
            if matches!(&item.id, PaletteResultId::PromptCommand(_))
                && score < MIN_PROMPT_COMMAND_MATCH_SCORE
            {
                return None;
            }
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

pub fn label_match_ranges(label: &str, query: &str) -> Vec<Range<usize>> {
    let normalized_label = label
        .char_indices()
        .flat_map(|(start, character)| {
            let source_range = start..start + character.len_utf8();
            character
                .to_lowercase()
                .map(move |lowercase| (lowercase, source_range.clone()))
        })
        .collect::<Vec<_>>();
    let mut ranges = query
        .split_whitespace()
        .filter_map(|word| {
            let normalized_word = word.to_lowercase().chars().collect::<Vec<_>>();
            if normalized_word.is_empty() {
                return None;
            }
            normalized_label
                .windows(normalized_word.len())
                .position(|window| {
                    window
                        .iter()
                        .map(|(character, _)| *character)
                        .eq(normalized_word.iter().copied())
                })
                .map(|start| {
                    normalized_label[start].1.start
                        ..normalized_label[start + normalized_word.len() - 1].1.end
                })
        })
        .collect::<Vec<_>>();
    ranges.sort_by_key(|range| range.start);

    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(previous) = merged.last_mut()
            && range.start <= previous.end
        {
            previous.end = previous.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

pub(super) fn visible_results(
    items: &[PaletteResult],
    query: &str,
    recent_seats: &[String],
) -> Vec<PaletteResult> {
    if query.trim().is_empty() {
        let mut priority = Vec::with_capacity(7);
        if is_no_project(items) {
            priority.push(PaletteCommandId::OpenProject);
        }
        priority.extend([
            PaletteCommandId::HandBackControl,
            PaletteCommandId::TakeControl,
            PaletteCommandId::OpenSelectedSeat,
            PaletteCommandId::NextSeatNeedingYou,
            PaletteCommandId::ToggleSidebar,
            PaletteCommandId::OpenProjectSwitcher,
        ]);
        let defaults = priority
            .iter()
            .filter_map(|id| {
                items.iter().find(|item| {
                    item.id == PaletteResultId::Command(*id)
                        && (item.availability.is_available()
                            || (id == &PaletteCommandId::TakeControl
                                && items.iter().any(|candidate| {
                                    candidate.id
                                        == PaletteResultId::Command(
                                            PaletteCommandId::OpenSelectedSeat,
                                        )
                                        && candidate.availability.is_available()
                                })))
                })
            })
            .take(5)
            .cloned()
            .collect::<Vec<_>>();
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
                    .find(|item| item.id == PaletteResultId::Seat(id.clone()))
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
        results.push(PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ClearSearch),
            "Search",
            "Clear search".to_owned(),
            "Show actions and recent seats".to_owned(),
            &["clear", "reset"],
            None,
            Availability::Available,
        ));
    }
    append_registry_status_rows(&mut results, items);
    results
}

fn is_no_project(items: &[PaletteResult]) -> bool {
    items.iter().any(|item| {
        item.id == PaletteResultId::Command(PaletteCommandId::NewWork)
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
