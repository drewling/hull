use crate::fixtures::{AppSeat, AppSnapshot};
use crate::seat_view::{ControlActionState, ControlPresentation};
use std::{collections::HashMap, ops::Range};

use crate::keymap::{self, ActionId, KeymapState};

const MAX_VISIBLE_SEATS: usize = 50;
const MIN_PROMPT_COMMAND_MATCH_SCORE: i32 = 200;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaletteCommandId {
    FocusSeatList,
    ToggleSidebar,
    OpenSelectedSeat,
    TakeControl,
    HandBackControl,
    ShowTranscript,
    ShowTerminal,
    PauseDelivery,
    ResumeDelivery,
    ReviewHeldMessages,
    StopWork,
    NextSeatNeedingYou,
    SwitchProject,
    OpenProjectSwitcher,
    OpenProject,
    ClearSearch,
    OpenInbox,
    OpenSettings,
    OpenShortcuts,
    OpenRoutines,
    OpenUserModel,
    NewWork,
    ScheduleWork,
    StartWork,
    UndoFileChanges,
    PreviewSampleVoiceDraft,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaletteResultId {
    Command(PaletteCommandId),
    PromptCommand(String),
    Seat(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Availability {
    Available,
    Unavailable(String),
}

impl Availability {
    fn is_available(&self) -> bool {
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
}

pub(crate) fn apply_keymap_shortcuts(results: &mut [PaletteResult], keymap: &KeymapState) {
    for result in results {
        let PaletteResultId::Command(command) = &result.id else {
            continue;
        };
        let action = match command {
            PaletteCommandId::ToggleSidebar => Some(ActionId::ToggleSidebar),
            PaletteCommandId::SwitchProject | PaletteCommandId::OpenProjectSwitcher => {
                Some(ActionId::SwitchProject)
            }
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
            PaletteCommandId::PreviewSampleVoiceDraft => Some(ActionId::PreviewSampleVoiceDraft),
            _ => None,
        };
        if let Some(action) = action {
            result.shortcut = keymap.chord(action).map(str::to_owned);
        }
    }
}

impl PaletteResult {
    fn new(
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
    let no_seat =
        Availability::Unavailable(if snapshot.screen == crate::fixtures::AppScreen::NoSeats {
            "No seats in this project".to_owned()
        } else {
            "No seat selected".to_owned()
        });
    let runtime_unavailable =
        Availability::Unavailable("Runtime actions are not available yet".to_owned());
    let disconnected = snapshot.screen == crate::fixtures::AppScreen::Disconnected;
    let mut results = control_actions(
        selected_seat,
        &no_seat,
        &runtime_unavailable,
        disconnected,
        control_state,
    );
    results.extend(project_actions(snapshot));
    results.extend(navigation_actions(
        snapshot,
        selected_seat_exists,
        selected_seat,
    ));
    results.extend(work_actions(start_work_reason));
    if crate::shell::runtime_data::new_work::sample_voice_preview_enabled() {
        results.insert(
            0,
            PaletteResult::new(
                PaletteResultId::Command(PaletteCommandId::PreviewSampleVoiceDraft),
                "Actions",
                "Preview sample voice draft".to_owned(),
                "Insert a sample draft in New Work. Sample, not speech.".to_owned(),
                &["voice", "dictation", "microphone", "new work"],
                keymap::chord(ActionId::PreviewSampleVoiceDraft).map(str::to_owned),
                Availability::Available,
            ),
        );
    }
    results.extend(snapshot.seats.iter().map(palette_seat_result));
    results
}

pub(crate) fn append_prompt_commands(
    results: &mut Vec<PaletteResult>,
    entries: &[hull_runtime::commands::CommandEntry],
) {
    use hull_runtime::commands::CommandKind;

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
}

fn work_actions(start_work_reason: Option<&str>) -> Vec<PaletteResult> {
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::NewWork),
            "Actions",
            "New work".to_owned(),
            "Open the composer for this project".to_owned(),
            &["new", "work", "task", "composer"],
            keymap::chord(ActionId::NewWork).map(str::to_owned),
            Availability::Available,
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ScheduleWork),
            "Actions",
            "Schedule work as a routine".to_owned(),
            start_work_reason.map_or_else(
                || "Create a routine from this ask".to_owned(),
                str::to_owned,
            ),
            &["schedule", "routine", "automation", "recurring"],
            keymap::chord(ActionId::ScheduleWork).map(str::to_owned),
            start_work_reason.map_or(Availability::Available, |reason| {
                Availability::Unavailable(reason.to_owned())
            }),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::StartWork),
            "Actions",
            "Start".to_owned(),
            start_work_reason
                .unwrap_or("Start the current ask")
                .to_owned(),
            &["start", "run", "submit", "send"],
            keymap::chord(ActionId::StartWork).map(str::to_owned),
            start_work_reason.map_or(Availability::Available, |reason| {
                Availability::Unavailable(reason.to_owned())
            }),
        ),
    ]
}

fn control_actions(
    selected_seat: Option<&AppSeat>,
    no_seat: &Availability,
    runtime_unavailable: &Availability,
    disconnected: bool,
    control_state: Option<ControlActionState>,
) -> Vec<PaletteResult> {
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
            selected_seat.map_or_else(
                || "Select a seat first".to_owned(),
                |seat| seat.name.clone(),
            ),
            &["control", "take over"],
            keymap::chord(ActionId::SeatControl).map(str::to_owned),
            take_control_availability(selected_seat, no_seat, disconnected, control_state),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::HandBackControl),
            "Actions",
            "Hand back control".to_owned(),
            "Return control to the agent".to_owned(),
            &["release", "control"],
            keymap::chord(ActionId::SeatControl).map(str::to_owned),
            hand_back_control_availability(selected_seat, no_seat, control_state),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ShowTranscript),
            "Actions",
            "Show transcript".to_owned(),
            "View the selected seat's conversation".to_owned(),
            &["messages", "conversation", "history"],
            None,
            if selected_seat.is_some() {
                runtime_unavailable.to_owned()
            } else {
                no_seat.to_owned()
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ShowTerminal),
            "Actions",
            "Show terminal".to_owned(),
            "View the selected seat's terminal".to_owned(),
            &["shell", "console"],
            None,
            if selected_seat.is_some() {
                runtime_unavailable.to_owned()
            } else {
                no_seat.to_owned()
            },
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::PauseDelivery),
            "Actions",
            "Pause automatic delivery".to_owned(),
            "Pause new work for this project".to_owned(),
            &["hold", "stop sending"],
            None,
            runtime_unavailable.to_owned(),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ResumeDelivery),
            "Actions",
            "Resume automatic delivery".to_owned(),
            "Resume queued work for this project".to_owned(),
            &["continue", "unpause"],
            None,
            runtime_unavailable.to_owned(),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ReviewHeldMessages),
            "Actions",
            "Review waiting messages…".to_owned(),
            "Inspect messages waiting for review".to_owned(),
            &["waiting", "approval", "review"],
            None,
            runtime_unavailable.to_owned(),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::StopWork),
            "Actions",
            "Stop work…".to_owned(),
            "Stop project work after confirmation".to_owned(),
            &["cancel", "terminate"],
            None,
            runtime_unavailable.clone(),
        ),
        undo_file_changes_action(selected_seat, no_seat, disconnected),
    ]
}

fn undo_file_changes_action(
    selected_seat: Option<&AppSeat>,
    no_seat: &Availability,
    disconnected: bool,
) -> PaletteResult {
    PaletteResult::new(
        PaletteResultId::Command(PaletteCommandId::UndoFileChanges),
        "Actions",
        "Undo file changes".to_owned(),
        selected_seat.map_or_else(
            || "Select a seat first".to_owned(),
            |seat| format!("Restore files from {}'s last change", seat.name),
        ),
        &["undo", "restore", "revert", "files"],
        None,
        undo_file_changes_availability(selected_seat, no_seat, disconnected),
    )
}

fn undo_file_changes_availability(
    selected_seat: Option<&AppSeat>,
    no_seat: &Availability,
    disconnected: bool,
) -> Availability {
    match selected_seat {
        None => no_seat.to_owned(),
        Some(_) if disconnected => Availability::Unavailable("Runtime disconnected".to_owned()),
        Some(seat) if seat.status == crate::fixtures::AppSeatStatus::Running => {
            Availability::Unavailable("Available when the seat is idle".to_owned())
        }
        Some(_) => Availability::Available,
    }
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
            "Runtime disconnected".to_owned()
        } else {
            "Seat is offline".to_owned()
        }),
        Some(crate::fixtures::AppSeatStatus::Human) => {
            Availability::Unavailable("You already have control".to_owned())
        }
        Some(_) if disconnected => Availability::Unavailable("Runtime disconnected".to_owned()),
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

fn project_actions(snapshot: &AppSnapshot) -> Vec<PaletteResult> {
    let recent_projects = if snapshot.recent_projects.is_empty() {
        "Open a project from disk".to_owned()
    } else {
        format!("Recent projects: {}", snapshot.recent_projects.join(", "))
    };
    vec![
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::SwitchProject),
            "Projects",
            "Switch project".to_owned(),
            "Choose another project".to_owned(),
            &["change project"],
            None,
            Availability::Unavailable(if snapshot.recent_projects.is_empty() {
                "No other projects are available".to_owned()
            } else {
                "Project switching is not available yet".to_owned()
            }),
        ),
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::OpenProject),
            "Projects",
            "Open project…".to_owned(),
            recent_projects,
            &["browse", "folder"],
            None,
            Availability::Unavailable("Project opening is not available yet".to_owned()),
        ),
    ]
}

fn navigation_actions(
    snapshot: &AppSnapshot,
    selected_seat_exists: bool,
    selected_seat: Option<&AppSeat>,
) -> Vec<PaletteResult> {
    let mut actions = vec![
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
            "Open this project's routines".to_owned(),
            &["routines", "automations", "schedule"],
            None,
            Availability::Available,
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
        PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou),
            "Actions",
            "Go to next seat that needs you".to_owned(),
            "Move to the next waiting or failed seat".to_owned(),
            &["waiting", "failed", "attention"],
            None,
            if snapshot.seats.iter().any(|seat| {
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
            "Return to the project seat roster".to_owned(),
            &["seats", "roster"],
            None,
            Availability::Available,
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
            selected_seat.map_or_else(|| "Selected seat".to_owned(), |seat| seat.name.clone()),
            &["selected", "detail"],
            None,
            if selected_seat_exists {
                Availability::Available
            } else if snapshot.screen == crate::fixtures::AppScreen::NoSeats {
                Availability::Unavailable("No seats in this project".to_owned())
            } else {
                Availability::Unavailable("No seat selected".to_owned())
            },
        ),
    ];
    actions.extend(settings_palette_actions());
    if !selected_seat_exists {
        actions
            .retain(|item| item.id != PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat));
    }
    actions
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

fn visible_results(
    items: &[PaletteResult],
    query: &str,
    recent_seats: &[String],
) -> Vec<PaletteResult> {
    if query.trim().is_empty() {
        let priority = [
            PaletteCommandId::ReviewHeldMessages,
            PaletteCommandId::HandBackControl,
            PaletteCommandId::TakeControl,
            PaletteCommandId::OpenSelectedSeat,
            PaletteCommandId::NextSeatNeedingYou,
            PaletteCommandId::ToggleSidebar,
            PaletteCommandId::SwitchProject,
            PaletteCommandId::OpenProjectSwitcher,
        ];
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
            return items
                .iter()
                .filter(|item| item.availability.is_available())
                .take(5)
                .cloned()
                .collect();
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
        return results;
    }

    let results = rank_results(items, query);
    if results.is_empty() {
        vec![PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ClearSearch),
            "Search",
            "Clear search".to_owned(),
            "Show actions and recent seats".to_owned(),
            &["clear", "reset"],
            None,
            Availability::Available,
        )]
    } else {
        results
    }
}

fn cap_seat_results(mut results: Vec<PaletteResult>) -> (Vec<PaletteResult>, usize) {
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaletteKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Escape,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaletteEffect {
    Close,
    Execute(PaletteResultId),
    Unavailable(String),
}

pub struct PaletteState {
    items: Vec<PaletteResult>,
    results: Vec<PaletteResult>,
    query: String,
    cursor_char: usize,
    selected_id: Option<PaletteResultId>,
    recent_seats: Vec<String>,
    seat_overflow: usize,
    is_open: bool,
}

impl PaletteState {
    pub fn new(items: Vec<PaletteResult>) -> Self {
        let (results, seat_overflow) = cap_seat_results(visible_results(&items, "", &[]));
        Self {
            items,
            results,
            query: String::new(),
            cursor_char: 0,
            selected_id: None,
            recent_seats: Vec::new(),
            seat_overflow,
            is_open: false,
        }
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.select_first_available();
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.query.clear();
        self.cursor_char = 0;
        (self.results, self.seat_overflow) =
            cap_seat_results(visible_results(&self.items, "", &self.recent_seats));
        self.selected_id = None;
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn query_with_caret(&self) -> String {
        let byte_index = self
            .query
            .char_indices()
            .nth(self.cursor_char)
            .map_or(self.query.len(), |(index, _)| index);
        format!(
            "{}│{}",
            &self.query[..byte_index],
            &self.query[byte_index..]
        )
    }

    pub fn results(&self) -> &[PaletteResult] {
        &self.results
    }

    pub fn selected_id(&self) -> Option<&PaletteResultId> {
        self.selected_id.as_ref()
    }

    pub fn selected_result(&self) -> Option<&PaletteResult> {
        self.results
            .iter()
            .find(|result| Some(&result.id) == self.selected_id.as_ref())
    }

    pub fn result_count(&self) -> usize {
        if self.query.trim().is_empty() {
            self.results.len() + self.seat_overflow
        } else if self.results.len() == 1
            && matches!(
                &self.results[0].id,
                PaletteResultId::Command(PaletteCommandId::ClearSearch)
            )
        {
            0
        } else {
            self.results.len() + self.seat_overflow
        }
    }

    pub fn seat_overflow_count(&self) -> usize {
        self.seat_overflow
    }

    pub fn seat_overflow_message(&self) -> Option<String> {
        (self.seat_overflow > 0)
            .then(|| format!("{} more seats. Keep typing to narrow.", self.seat_overflow))
    }

    pub fn select_result(&mut self, id: &PaletteResultId) -> bool {
        if self.results.iter().any(|result| &result.id == id) {
            self.selected_id = Some(id.clone());
            true
        } else {
            false
        }
    }

    pub fn remember_seat(&mut self, id: &str) {
        self.recent_seats.retain(|recent| recent != id);
        self.recent_seats.insert(0, id.to_owned());
        self.recent_seats.truncate(5);
        if self.query.is_empty() {
            (self.results, self.seat_overflow) =
                cap_seat_results(visible_results(&self.items, "", &self.recent_seats));
        }
    }

    pub(crate) fn prioritize_running_seats(&mut self, seats: &[crate::fixtures::AppSeat]) {
        for seat in seats
            .iter()
            .filter(|seat| seat.status == crate::fixtures::AppSeatStatus::Running)
        {
            self.remember_seat(&seat.id);
        }
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.cursor_char = self.query.chars().count();
        self.refresh_results();
    }

    pub fn insert_text(&mut self, text: &str) {
        let byte_index = self
            .query
            .char_indices()
            .nth(self.cursor_char)
            .map_or(self.query.len(), |(index, _)| index);
        self.query.insert_str(byte_index, text);
        self.cursor_char += text.chars().count();
        self.refresh_results();
    }

    pub fn backspace(&mut self) {
        if self.cursor_char == 0 {
            return;
        }
        let byte_end = self
            .query
            .char_indices()
            .nth(self.cursor_char)
            .map_or(self.query.len(), |(index, _)| index);
        let byte_start = self
            .query
            .char_indices()
            .nth(self.cursor_char - 1)
            .map_or(0, |(index, _)| index);
        self.query.replace_range(byte_start..byte_end, "");
        self.cursor_char -= 1;
        self.refresh_results();
    }

    pub fn delete_forward(&mut self) {
        let Some((byte_start, character)) = self.query.char_indices().nth(self.cursor_char) else {
            return;
        };
        self.query
            .replace_range(byte_start..byte_start + character.len_utf8(), "");
        self.refresh_results();
    }

    pub fn move_cursor(&mut self, delta: isize) {
        self.cursor_char = self
            .cursor_char
            .saturating_add_signed(delta)
            .min(self.query.chars().count());
    }

    pub fn move_cursor_to_end(&mut self) {
        self.cursor_char = self.query.chars().count();
    }

    pub fn move_cursor_to_start(&mut self) {
        self.cursor_char = 0;
    }

    fn refresh_results(&mut self) {
        (self.results, self.seat_overflow) = cap_seat_results(visible_results(
            &self.items,
            &self.query,
            &self.recent_seats,
        ));
        self.select_first_result();
    }

    pub fn replace_items(&mut self, items: Vec<PaletteResult>) {
        let prior_selection = self.selected_id.clone();
        let prior_index = prior_selection
            .as_ref()
            .and_then(|id| self.results.iter().position(|result| &result.id == id));
        self.items = items;
        (self.results, self.seat_overflow) = cap_seat_results(visible_results(
            &self.items,
            &self.query,
            &self.recent_seats,
        ));
        if let Some(id) = prior_selection.filter(|id| self.results.iter().any(|r| &r.id == id)) {
            self.selected_id = Some(id);
        } else if let Some(index) = prior_index.filter(|_| !self.results.is_empty()) {
            self.selected_id = Some(self.results[index.min(self.results.len() - 1)].id.clone());
        } else {
            self.select_first_available();
        }
    }

    pub fn handle_key(&mut self, key: PaletteKey) -> Option<PaletteEffect> {
        if !self.is_open {
            return None;
        }
        match key {
            PaletteKey::Up => {
                self.move_selection(false);
                None
            }
            PaletteKey::Down => {
                self.move_selection(true);
                None
            }
            PaletteKey::PageUp => {
                self.move_selection_by(-8);
                None
            }
            PaletteKey::PageDown => {
                self.move_selection_by(8);
                None
            }
            PaletteKey::Enter => self.activate_selected(),
            PaletteKey::Escape => {
                self.close();
                Some(PaletteEffect::Close)
            }
        }
    }

    fn move_selection(&mut self, forward: bool) {
        if self.results.is_empty() {
            self.selected_id = None;
            return;
        }

        let selected_index = self.selected_id.as_ref().and_then(|selected_id| {
            self.results
                .iter()
                .position(|result| &result.id == selected_id)
        });
        let next_index = match (selected_index, forward) {
            (None, true) => 0,
            (None | Some(0), false) => self.results.len() - 1,
            (Some(index), true) => (index + 1) % self.results.len(),
            (Some(index), false) => index - 1,
        };
        self.selected_id = Some(self.results[next_index].id.clone());
    }

    fn move_selection_by(&mut self, delta: isize) {
        if self.results.is_empty() {
            self.selected_id = None;
            return;
        }
        let current = self
            .selected_id
            .as_ref()
            .and_then(|id| self.results.iter().position(|result| &result.id == id))
            .unwrap_or(0);
        let next = current
            .saturating_add_signed(delta)
            .min(self.results.len() - 1);
        self.selected_id = Some(self.results[next].id.clone());
    }

    fn activate_selected(&self) -> Option<PaletteEffect> {
        let result = self
            .results
            .iter()
            .find(|result| Some(&result.id) == self.selected_id.as_ref())?;
        match &result.availability {
            Availability::Available => Some(PaletteEffect::Execute(result.id.clone())),
            Availability::Unavailable(reason) => Some(PaletteEffect::Unavailable(reason.clone())),
        }
    }

    fn select_first_available(&mut self) {
        self.selected_id = self
            .results
            .iter()
            .find(|result| result.availability.is_available())
            .or_else(|| self.results.first())
            .map(|result| result.id.clone());
    }

    fn select_first_result(&mut self) {
        self.selected_id = self.results.first().map(|result| result.id.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Availability, PaletteCommandId, PaletteKey, PaletteResult, PaletteResultId, PaletteState,
        app_palette_results, app_palette_results_with_control, append_prompt_commands,
        rank_results,
    };
    use crate::fixtures::{AppScreen, fixture_snapshot};
    use crate::keymap::{self, ActionId};
    use crate::seat_view::{ControlActionState, ControlPresentation};
    use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

    fn result(id: &str, label: &str, detail: &str, available: bool) -> PaletteResult {
        PaletteResult::new(
            PaletteResultId::Seat(id.to_owned()),
            "Test",
            label.to_owned(),
            detail.to_owned(),
            &[],
            None,
            if available {
                Availability::Available
            } else {
                Availability::Unavailable("Unavailable in this fixture".to_owned())
            },
        )
    }

    #[test]
    fn fuzzy_search_is_case_insensitive_and_prefers_prefix_matches() {
        let items = vec![
            result("gapped", "Go to seats", "Open seat roster", true),
            result("prefix", "Seats", "Go to seat roster", true),
            result("miss", "Inbox", "Decision queue", true),
        ];

        let ranked = rank_results(&items, "seat");

        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].id, PaletteResultId::Seat("prefix".to_owned()));
        assert_eq!(ranked[1].id, PaletteResultId::Seat("gapped".to_owned()));
    }

    #[test]
    fn unavailable_matches_sort_after_runnable_items_in_the_same_section() {
        let items = vec![
            result("offline", "Seat Alpha", "Waiting", false),
            result("ready", "Seat Beta", "Waiting", true),
        ];

        let ranked = rank_results(&items, "seat");

        assert_eq!(ranked[0].id, PaletteResultId::Seat("ready".to_owned()));
        assert_eq!(ranked[1].id, PaletteResultId::Seat("offline".to_owned()));
    }

    #[test]
    fn empty_query_keeps_registry_order_and_nonmatches_are_removed() {
        let items = vec![
            result("one", "First", "", true),
            result("two", "Second", "", true),
        ];

        assert_eq!(rank_results(&items, "")[0].id, items[0].id);
        assert_eq!(rank_results(&items, "xyz").as_slice(), &[]);
    }

    #[test]
    fn search_requires_each_word_to_match_label_detail_or_keywords() {
        let mut item = result("one", "Take control", "Selected seat", true);
        item.keywords = vec!["agent".to_owned(), "handoff".to_owned()];

        assert_eq!(rank_results(&[item.clone()], "take handoff").len(), 1);
        assert_eq!(rank_results(&[item], "take nonexistent").as_slice(), &[]);
    }

    #[test]
    fn prompt_commands_show_source_description_and_accept_slash_arguments() {
        let mut results = Vec::new();
        append_prompt_commands(
            &mut results,
            &[
                CommandEntry {
                    name: "review".to_owned(),
                    description: "Review the current change".to_owned(),
                    source: Some(".agents/commands/review.md".into()),
                    kind: CommandKind::Custom,
                    scope: Some(CommandScope::Project),
                    shadowed_sources: vec![".claude/commands/review.md".into()],
                },
                CommandEntry {
                    name: "help".to_owned(),
                    description: "Show available commands".to_owned(),
                    source: None,
                    kind: CommandKind::BuiltIn,
                    scope: None,
                    shadowed_sources: Vec::new(),
                },
            ],
        );

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "/review");
        assert_eq!(results[0].group, "Commands and skills");
        assert!(results[0].detail.contains("Project command"));
        assert!(results[0].detail.contains("Review the current change"));
        assert!(results[0].detail.contains("Also defined in 1 other place"));
        assert_eq!(rank_results(&results, "/review current diff").len(), 1);
    }

    #[test]
    fn prompt_command_name_match_beats_short_description_only_matches() {
        let mut commands = Vec::new();
        append_prompt_commands(
            &mut commands,
            &[
                CommandEntry {
                    name: "review-diff".to_owned(),
                    description: "Review the current change".to_owned(),
                    source: None,
                    kind: CommandKind::Custom,
                    scope: Some(CommandScope::Project),
                    shadowed_sources: Vec::new(),
                },
                CommandEntry {
                    name: "impeccable".to_owned(),
                    description: "A general interface design guide".to_owned(),
                    source: None,
                    kind: CommandKind::Skill,
                    scope: Some(CommandScope::User),
                    shadowed_sources: Vec::new(),
                },
                CommandEntry {
                    name: "polish".to_owned(),
                    description: "Use when reviewing a visual design".to_owned(),
                    source: None,
                    kind: CommandKind::Skill,
                    scope: Some(CommandScope::User),
                    shadowed_sources: Vec::new(),
                },
            ],
        );

        let ranked = rank_results(&commands, "review");

        assert_eq!(ranked.len(), 1);
        assert_eq!(
            ranked[0].id,
            PaletteResultId::PromptCommand("review-diff".to_owned())
        );
        assert_eq!(
            rank_results(&commands, "impeccable")[0].id,
            PaletteResultId::PromptCommand("impeccable".to_owned())
        );
        assert_eq!(
            rank_results(&commands, "visual design")[0].id,
            PaletteResultId::PromptCommand("polish".to_owned())
        );
        assert_eq!(
            commands[0].detail,
            "Project command · Review the current change"
        );
        assert_eq!(
            commands[1].detail,
            "User skill · A general interface design guide"
        );
        assert_eq!(
            commands[2].detail,
            "User skill · Use when reviewing a visual design"
        );
    }

    #[test]
    fn query_cursor_edits_unicode_without_splitting_utf8() {
        let mut state = PaletteState::new(vec![result("one", "One", "", true)]);
        state.set_query("猫a");
        state.move_cursor(-1);
        state.insert_text("é");
        assert_eq!(state.query(), "猫éa");
        state.backspace();
        assert_eq!(state.query(), "猫a");
        state.move_cursor_to_start();
        state.delete_forward();
        assert_eq!(state.query(), "a");
    }

    #[test]
    fn fixture_registry_uses_stable_seat_ids_and_explains_unavailable_actions() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let seat = results
            .iter()
            .find(|item| item.label == "impl")
            .expect("fixture seat should be searchable");
        assert_eq!(seat.id, PaletteResultId::Seat("seat-impl-core".to_owned()));

        assert!(!results
            .iter()
            .any(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat)));

        assert!(results.iter().all(|item| {
            item.shortcut.is_none()
                || matches!(
                    &item.id,
                    PaletteResultId::Command(
                        PaletteCommandId::ToggleSidebar
                            | PaletteCommandId::OpenProjectSwitcher
                            | PaletteCommandId::NewWork
                            | PaletteCommandId::ScheduleWork
                            | PaletteCommandId::StartWork
                            | PaletteCommandId::PreviewSampleVoiceDraft
                            | PaletteCommandId::TakeControl
                            | PaletteCommandId::HandBackControl
                            | PaletteCommandId::OpenInbox
                            | PaletteCommandId::OpenSettings
                            | PaletteCommandId::OpenShortcuts
                            | PaletteCommandId::SwitchProject
                    )
                )
        }));
    }

    #[test]
    fn undo_file_changes_palette_action_requires_an_idle_selected_seat() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Idle;
        let idle = app_palette_results(&snapshot, Some(&selected_id), None);
        let undo = idle
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::UndoFileChanges))
            .expect("Undo stays searchable for the selected seat");
        assert_eq!(undo.label, "Undo file changes");
        assert_eq!(undo.availability, Availability::Available);

        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;
        let running = app_palette_results(&snapshot, Some(&selected_id), None);
        let undo = running
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::UndoFileChanges))
            .expect("Undo remains discoverable while unavailable");
        assert_eq!(
            undo.availability,
            Availability::Unavailable("Available when the seat is idle".to_owned())
        );
    }

    #[test]
    fn empty_palette_surfaces_running_seats_and_selected_seat_actions() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;

        let items = app_palette_results(&snapshot, None, None);
        let mut palette = PaletteState::new(items);
        palette.prioritize_running_seats(&snapshot.seats);
        palette.open();
        assert!(palette.results().iter().any(|item| {
            item.id == PaletteResultId::Seat(selected_id.clone()) && item.group == "Seats"
        }));

        let selected = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::Observing,
                can_take_control: true,
                can_hand_back_control: false,
            }),
        );
        let palette = PaletteState::new(selected);
        assert!(palette.results().iter().any(|item| {
            item.id == PaletteResultId::Command(PaletteCommandId::TakeControl)
                && item.availability == Availability::Available
        }));
        assert!(palette.results().iter().any(|item| {
            item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat)
                && item.availability == Availability::Available
        }));

        let project_home =
            app_palette_results_with_control(&snapshot, Some(&selected_id), None, None);
        let palette = PaletteState::new(project_home);
        let open = palette
            .results()
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat))
            .expect("Open selected seat stays discoverable");
        let take = palette
            .results()
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("Take control stays discoverable for the selected running seat");
        assert_eq!(open.availability, Availability::Available);
        assert_eq!(open.detail, snapshot.seats[0].name);
        assert_eq!(
            take.availability,
            Availability::Unavailable("Open this seat first".to_owned())
        );
        assert_eq!(take.detail, snapshot.seats[0].name);
    }

    #[test]
    fn running_seat_detail_omits_separator_when_age_is_empty() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;
        snapshot.seats[0].age.clear();
        snapshot.seats[0].pod = None;

        let result = app_palette_results(&snapshot, None, None)
            .into_iter()
            .find(|item| item.id == PaletteResultId::Seat(snapshot.seats[0].id.clone()))
            .expect("running seat is listed");

        assert_eq!(result.detail, "Running");
    }

    #[test]
    fn take_control_is_available_while_observing_a_running_seat() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;

        let observing = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::Observing,
                can_take_control: true,
                can_hand_back_control: false,
            }),
        );
        let take = observing
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("Take control remains discoverable");
        let hand_back = observing
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::HandBackControl))
            .expect("Hand back remains discoverable");
        assert_eq!(take.availability, Availability::Available);
        assert_eq!(
            take.shortcut.as_deref(),
            keymap::chord(ActionId::SeatControl)
        );
        assert_eq!(
            hand_back.shortcut.as_deref(),
            keymap::chord(ActionId::SeatControl)
        );
        assert_eq!(
            hand_back.availability,
            Availability::Unavailable("You don't have control".to_owned())
        );
        let mut palette = PaletteState::new(observing);
        palette.set_query("take control");
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(PaletteResultId::Command(
                PaletteCommandId::TakeControl
            )))
        );
    }

    #[test]
    fn blocked_control_action_is_unavailable() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;
        let blocked = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::Blocked,
                can_take_control: false,
                can_hand_back_control: false,
            }),
        );
        let mut palette = PaletteState::new(blocked);
        palette.set_query("take control");
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Unavailable(
                "Seat control is not available right now".to_owned()
            ))
        );
    }

    #[test]
    fn hand_back_is_available_only_while_holding_control() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Human;
        let held = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::YouHaveControl,
                can_take_control: false,
                can_hand_back_control: true,
            }),
        );
        let take = held
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("Take control remains discoverable");
        let hand_back = held
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::HandBackControl))
            .expect("Hand back remains discoverable");
        assert_eq!(
            take.availability,
            Availability::Unavailable("You already have control".to_owned())
        );
        assert_eq!(hand_back.availability, Availability::Available);
        let mut palette = PaletteState::new(held);
        palette.set_query("hand back control");
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(PaletteResultId::Command(
                PaletteCommandId::HandBackControl
            )))
        );
    }

    #[test]
    fn hand_back_is_disabled_during_the_handing_back_transition() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Human;
        let handing_back = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::HandingBack,
                can_take_control: false,
                can_hand_back_control: false,
            }),
        );
        let hand_back = handing_back
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::HandBackControl))
            .expect("Hand back remains discoverable during the transition");
        assert_eq!(
            hand_back.availability,
            Availability::Unavailable("Handing back control".to_owned())
        );
    }

    #[test]
    fn routines_navigation_is_available_and_searchable() {
        let results = app_palette_results(
            &fixture_snapshot(AppScreen::Populated),
            None,
            Some("Open New work first"),
        );
        let routine = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenRoutines))
            .expect("Routines navigation command should be registered");

        assert_eq!(routine.label, "Go to Routines");
        assert_eq!(routine.detail, "Open this project's routines");
        assert_eq!(routine.availability, Availability::Available);
        assert_eq!(rank_results(&results, "routines")[0].id, routine.id);
    }

    #[test]
    fn schedule_work_palette_action_is_gated_by_new_work_readiness() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let ready = app_palette_results(&snapshot, None, None);
        let schedule = ready
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::ScheduleWork))
            .expect("Schedule work command should be registered");
        assert_eq!(
            schedule.shortcut.as_deref(),
            keymap::chord(ActionId::ScheduleWork)
        );
        assert_eq!(schedule.availability, Availability::Available);

        let blocked =
            app_palette_results(&snapshot, None, Some("Add a short description of the work"));
        let schedule = blocked
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::ScheduleWork))
            .expect("Schedule work command should remain discoverable");
        assert_eq!(
            schedule.availability,
            Availability::Unavailable("Add a short description of the work".to_owned())
        );
    }

    #[test]
    fn new_work_is_searchable_and_start_explains_when_the_composer_is_closed() {
        let results = app_palette_results(
            &fixture_snapshot(AppScreen::Populated),
            None,
            Some("Open New work first"),
        );
        let new_work = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::NewWork))
            .expect("New work command is registered");
        assert_eq!(new_work.availability, Availability::Available);
        assert_eq!(rank_results(&results, "composer")[0].id, new_work.id);

        let start = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::StartWork))
            .expect("Start command is registered");
        assert_eq!(start.label, "Start");
        assert_eq!(
            start.availability,
            Availability::Unavailable("Open New work first".to_owned())
        );
        assert_eq!(rank_results(&results, "start")[0].id, start.id);
        let mut status_matches = results.clone();
        for seat in status_matches
            .iter_mut()
            .filter(|item| matches!(&item.id, PaletteResultId::Seat(_)))
        {
            seat.detail = "Idle · Not started".to_owned();
        }
        assert_eq!(rank_results(&status_matches, "start")[0].id, start.id);

        let valid = app_palette_results(&fixture_snapshot(AppScreen::Populated), None, None);
        let valid_start = valid
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::StartWork))
            .expect("Start command remains registered");
        assert_eq!(valid_start.availability, Availability::Available);
    }

    #[test]
    fn fixture_registry_explains_no_seats_and_disconnected_runtime() {
        let no_seats = app_palette_results(
            &fixture_snapshot(AppScreen::NoSeats),
            None,
            Some("Open New work first"),
        );
        assert!(!no_seats
            .iter()
            .any(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat)));
        let take_control = no_seats
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("registered command");
        assert_eq!(
            take_control.availability,
            Availability::Unavailable("No seats in this project".to_owned())
        );

        let snapshot = fixture_snapshot(AppScreen::Disconnected);
        let disconnected = app_palette_results(
            &snapshot,
            Some(&snapshot.seats[0].id),
            Some("Open New work first"),
        );
        let seat_results = disconnected
            .iter()
            .filter(|item| matches!(&item.id, PaletteResultId::Seat(_)))
            .collect::<Vec<_>>();
        assert_eq!(seat_results.len(), snapshot.seats.len());
        assert!(
            seat_results
                .iter()
                .all(|seat| seat.availability == Availability::Available)
        );
        let stale_seat = (*seat_results[0]).clone();
        let mut palette = PaletteState::new(vec![stale_seat.clone()]);
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(stale_seat.id.clone()))
        );

        let mut single_stale = fixture_snapshot(AppScreen::Populated);
        single_stale.seats.truncate(1);
        single_stale.seats[0].status = crate::fixtures::AppSeatStatus::Stale;
        let single_stale = app_palette_results(&single_stale, None, Some("Open New work first"));
        let single_stale_seat = single_stale
            .iter()
            .find(|item| matches!(&item.id, PaletteResultId::Seat(_)))
            .expect("single stale seat remains in the palette");
        assert_eq!(single_stale_seat.availability, Availability::Available);

        let take_control = disconnected
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("registered command");
        assert_eq!(
            take_control.availability,
            Availability::Unavailable("Runtime disconnected".to_owned())
        );
    }

    #[test]
    fn no_project_open_project_explains_recent_projects_and_unavailable_action() {
        let mut snapshot = fixture_snapshot(AppScreen::NoProject);
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let open_project = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("registered command");

        assert!(open_project.detail.contains("Hull"));
        assert!(open_project.detail.contains("OpenRig"));
        assert!(matches!(
            &open_project.availability,
            Availability::Unavailable(reason) if reason.contains("not available yet")
        ));

        snapshot.recent_projects.clear();
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let open_project = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("registered command");
        assert_eq!(open_project.detail, "Open a project from disk");
    }

    #[test]
    fn thousand_matching_seats_are_capped_with_an_info_row_count() {
        let items = (0..1_000)
            .map(|index| {
                result(
                    &format!("seat-{index:03}"),
                    &format!("Seat {index:03}"),
                    "",
                    true,
                )
            })
            .collect();
        let mut state = PaletteState::new(items);
        state.set_query("seat");

        assert_eq!(state.result_count(), 1_000);
        assert_eq!(
            state
                .results()
                .iter()
                .filter(|item| matches!(item.id, PaletteResultId::Seat(_)))
                .count(),
            50
        );
        assert_eq!(state.seat_overflow_count(), 950);
        assert_eq!(
            state.seat_overflow_message().as_deref(),
            Some("950 more seats. Keep typing to narrow.")
        );

        state.set_query("seat-999");
        assert_eq!(state.seat_overflow_count(), 0);
        assert_eq!(state.results().len(), 1);
    }

    #[test]
    fn selection_stays_on_identity_when_results_reorder() {
        let first = result("first", "Alpha", "", true);
        let second = result("second", "Beta", "", true);
        let mut state = PaletteState::new(vec![first.clone(), second.clone()]);
        state.open();
        state.handle_key(PaletteKey::Down);
        assert_eq!(state.selected_id(), Some(&second.id));

        state.replace_items(vec![second.clone(), first]);

        assert_eq!(state.selected_id(), Some(&second.id));
    }

    #[test]
    fn recently_opened_seats_appear_after_default_actions() {
        let seat = result("seat-a", "Seat A", "Running", true);
        let action = PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ToggleSidebar),
            "View",
            "Toggle sidebar".to_owned(),
            "Show sidebar".to_owned(),
            &["sidebar"],
            None,
            Availability::Available,
        );
        let mut state = PaletteState::new(vec![action, seat]);

        state.remember_seat("seat-a");

        assert_eq!(state.results().last().unwrap().group, "Seats");
        assert_eq!(
            state.results().last().unwrap().id,
            PaletteResultId::Seat("seat-a".to_owned())
        );
    }

    #[test]
    fn movement_includes_unavailable_results_and_enter_explains_them() {
        let available = result("available", "Available", "", true);
        let unavailable = result("unavailable", "Unavailable", "", false);
        let mut state = PaletteState::new(vec![available.clone(), unavailable]);
        state.set_query("able");
        state.open();

        state.handle_key(PaletteKey::Down);
        assert_eq!(
            state.selected_id(),
            Some(&PaletteResultId::Seat("unavailable".to_owned()))
        );
        assert_eq!(
            state.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Unavailable(
                "Unavailable in this fixture".to_owned()
            ))
        );
    }

    #[test]
    fn escape_closes_without_executing() {
        let mut state = PaletteState::new(vec![result("one", "One", "", true)]);
        state.open();

        assert_eq!(
            state.handle_key(PaletteKey::Escape),
            Some(super::PaletteEffect::Close)
        );
        assert!(!state.is_open());
    }

    #[test]
    fn no_match_count_excludes_the_clear_search_row() {
        let mut state = PaletteState::new(vec![result("one", "Alpha", "", true)]);
        state.set_query("not-found");

        assert_eq!(state.results().len(), 1);
        assert_eq!(state.result_count(), 0);
    }

    #[test]
    fn query_edits_select_the_first_current_match() {
        let alpha = result("alpha", "Alpha", "", true);
        let beta = result("beta", "Beta", "", true);
        let mut state = PaletteState::new(vec![alpha.clone(), beta.clone()]);
        state.open();
        state.select_result(&beta.id);

        state.insert_text("a");

        assert_eq!(state.selected_id(), Some(&alpha.id));
    }

    #[test]
    fn selected_seat_becoming_stale_cannot_execute_on_enter() {
        let available = result("seat", "Seat Alpha", "Running", true);
        let offline = result("seat", "Seat Alpha", "Stale", false);
        let mut state = PaletteState::new(vec![available.clone()]);
        state.set_query("alpha");
        state.open();
        assert!(state.select_result(&available.id));

        state.replace_items(vec![offline]);

        assert_eq!(
            state.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Unavailable(
                "Unavailable in this fixture".to_owned()
            ))
        );
    }

    #[test]
    fn label_highlights_only_label_matches_and_preserves_unicode_boundaries() {
        use super::label_match_ranges;

        assert_eq!(label_match_ranges("Take control", "take"), vec![0..4]);
        assert_eq!(
            label_match_ranges("Take control", "handoff"),
            Vec::<std::ops::Range<usize>>::new()
        );
        let label = "İstanbul";
        let ranges = label_match_ranges(label, "i");
        assert_eq!(&label[ranges[0].clone()], "İ");
    }
}
