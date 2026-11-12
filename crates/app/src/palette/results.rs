use crate::view_model::SeatRoster;
use crate::view_model::app_seat_status_for_view;
use hull_core::SeatView;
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
    StopWork,
    NextSeatNeedingYou,
    OpenProjectSwitcher,
    OpenProject,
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
            PaletteCommandId::OpenProjectSwitcher => Some(ActionId::SwitchProject),
            PaletteCommandId::OpenInbox => Some(ActionId::OpenInbox),
            PaletteCommandId::OpenSettings | PaletteCommandId::OpenShortcuts => {
                Some(ActionId::OpenSettings)
            }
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
    snapshot: &SeatRoster,
    selected_seat_id: Option<hull_core::SeatId>,
    start_work_reason: Option<&str>,
) -> Vec<PaletteResult> {
    let selected_seat_exists =
        selected_seat_id.is_some_and(|id| snapshot.seats.iter().any(|seat| seat.seat == id));
    let selected_seat =
        selected_seat_id.and_then(|id| snapshot.seats.iter().find(|seat| seat.seat == id));
    let no_project = snapshot.project_name.is_none();
    let runtime_unavailable = Availability::Unavailable(if no_project {
        NO_PROJECT_REASON.to_owned()
    } else {
        "Connect Hull to use actions".to_owned()
    });
    let mut results = action_results(&runtime_unavailable, no_project);
    results.extend(project_actions());
    results.extend(navigation_actions(
        snapshot,
        selected_seat_exists,
        selected_seat,
    ));
    results.extend(work_actions(start_work_reason, no_project));
    let pod_labels = crate::view_model::pod_labels(&snapshot.seats);
    results.extend(
        snapshot
            .seats
            .iter()
            .map(|seat| palette_seat_result(seat, &pod_labels)),
    );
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
                "Open the New work sheet for this project".to_owned()
            },
            &["new", "work", "task", "composer"],
            None,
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

fn action_results(runtime_unavailable: &Availability, no_project: bool) -> Vec<PaletteResult> {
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

fn palette_seat_result(
    seat: &SeatView,
    pod_labels: &HashMap<hull_core::PodId, String>,
) -> PaletteResult {
    let pod = match &seat.pod {
        Ok(Some(pod)) => pod_labels.get(pod).map(String::as_str),
        _ => None,
    };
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
    recent_seats: &[hull_core::SeatId],
) -> Vec<PaletteResult> {
    if query.trim().is_empty() {
        let mut priority = Vec::with_capacity(5);
        if is_no_project(items) {
            priority.push(PaletteCommandId::OpenProject);
        }
        priority.extend([
            PaletteCommandId::OpenSelectedSeat,
            PaletteCommandId::NextSeatNeedingYou,
            PaletteCommandId::ToggleSidebar,
            PaletteCommandId::OpenProjectSwitcher,
        ]);
        let defaults = priority
            .iter()
            .filter_map(|id| {
                items.iter().find(|item| {
                    item.id == PaletteResultId::Command(*id) && item.availability.is_available()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view_model::{CaptureState, fixture_snapshot};
    use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

    fn result(id: &str, label: &str, detail: &str, available: bool) -> PaletteResult {
        PaletteResult::new(
            PaletteResultId::Seat(hull_core::SeatId::from_uuid(uuid::Uuid::from_u128(
                id.bytes()
                    .fold(0_u128, |value, byte| value * 256 + u128::from(byte)),
            ))),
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
    fn skipped_definition_details_preserve_stored_paths_reasons_and_order() {
        use hull_runtime::commands::{CommandDiagnostic, CommandDiagnosticKind};

        let diagnostics = [
            CommandDiagnostic {
                source: ".agents/commands/Bad.md".into(),
                message: "filename must be lowercase".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
            CommandDiagnostic {
                source: ".claude/skills/duplicate/SKILL.md".into(),
                message: "shadowed by a higher-priority definition".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
            CommandDiagnostic {
                source: "project/.agents".into(),
                message: "some files could not be scanned".to_owned(),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        ];
        let mut results = Vec::new();

        append_prompt_command_diagnostics(&mut results, &diagnostics);

        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].diagnostic_details,
            [
                PaletteDiagnosticDetail {
                    path: ".agents/commands/Bad.md".to_owned(),
                    reason: "filename must be lowercase".to_owned(),
                },
                PaletteDiagnosticDetail {
                    path: ".claude/skills/duplicate/SKILL.md".to_owned(),
                    reason: "shadowed by a higher-priority definition".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn fuzzy_search_is_case_insensitive_and_filters_nonmatches() {
        let items = vec![
            result("gapped", "Go to seats", "Open seat roster", true),
            result("prefix", "Seats", "Go to seat roster", true),
            result("miss", "Inbox", "Decision queue", true),
        ];

        let ranked = rank_results(&items, "seat");

        assert_eq!(ranked.len(), 2);
    }

    #[test]
    fn search_requires_each_word_to_match_label_detail_or_keywords() {
        let mut item = result("one", "Open folder", "Selected seat", true);
        item.keywords = vec!["agent".to_owned(), "handoff".to_owned()];

        assert_eq!(rank_results(&[item.clone()], "open handoff").len(), 1);
        assert_eq!(rank_results(&[item], "open nonexistent").as_slice(), &[]);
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
    fn fixture_registry_uses_stable_seat_ids_and_current_command_shortcuts() {
        let snapshot = fixture_snapshot(CaptureState::Populated);
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let seat = results
            .iter()
            .find(|item| item.label == "impl")
            .expect("fixture seat should be searchable");
        assert_eq!(
            seat.id,
            PaletteResultId::Seat(hull_core::SeatId::from_uuid(uuid::Uuid::from_u128(5)))
        );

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
                            | PaletteCommandId::OpenInbox
                            | PaletteCommandId::OpenSettings
                            | PaletteCommandId::OpenShortcuts
                    )
                )
        }));
    }

    #[test]
    fn fresh_store_keeps_open_folder_first_and_explains_project_bound_commands() {
        const REASON: &str = "Open a project folder first.";

        let results = app_palette_results(&fixture_snapshot(CaptureState::NoProject), None, None);
        let open_folder = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("Open folder remains registered without a project");
        assert_eq!(open_folder.label, "Open folder");
        assert_eq!(open_folder.availability, Availability::Available);

        for command in [
            PaletteCommandId::NewWork,
            PaletteCommandId::ScheduleWork,
            PaletteCommandId::StartWork,
            PaletteCommandId::OpenRoutines,
            PaletteCommandId::NextSeatNeedingYou,
            PaletteCommandId::FocusSeatList,
            PaletteCommandId::OpenSelectedSeat,
            PaletteCommandId::StopWork,
        ] {
            let item = results
                .iter()
                .find(|item| item.id == PaletteResultId::Command(command))
                .unwrap_or_else(|| panic!("{command:?} remains discoverable without a project"));
            assert_eq!(item.detail, REASON, "{command:?} detail");
            assert_eq!(
                item.availability,
                Availability::Unavailable(REASON.to_owned()),
                "{command:?} availability"
            );
        }

        let empty = visible_results(&results, "", &[]);
        assert_eq!(empty.first().map(|item| &item.id), Some(&open_folder.id));
        assert!(
            empty
                .first()
                .is_some_and(|item| item.availability.is_available())
        );

        for query in ["folder", "open", "project", "new"] {
            let visible = visible_results(&results, query, &[]);
            let folder_index = visible
                .iter()
                .position(|item| item.id == open_folder.id)
                .unwrap_or_else(|| panic!("Open folder matches {query:?}"));
            if query == "new" {
                let first_unavailable = visible
                    .iter()
                    .position(|item| !item.availability.is_available())
                    .expect("New work stays listed as unavailable");
                assert!(folder_index < first_unavailable);
            }
        }
    }

    #[test]
    fn new_work_is_searchable_and_start_explains_when_the_composer_is_closed() {
        let results = app_palette_results(
            &fixture_snapshot(CaptureState::Populated),
            None,
            Some("Open New work first"),
        );
        let new_work = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::NewWork))
            .expect("New work command is registered");
        assert_eq!(new_work.availability, Availability::Available);
        assert_eq!(new_work.detail, "Open the New work sheet for this project");
        assert_eq!(new_work.shortcut, None);
        let mut with_keymap = results.clone();
        apply_keymap_shortcuts(&mut with_keymap, &KeymapState::default());
        let modal = with_keymap
            .iter()
            .find(|item| item.id == new_work.id)
            .unwrap();
        assert_eq!(
            modal.shortcut, None,
            "the modal does not own the lead-chat shortcut"
        );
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

        let valid = app_palette_results(&fixture_snapshot(CaptureState::Populated), None, None);
        let valid_start = valid
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::StartWork))
            .expect("Start command remains registered");
        assert_eq!(valid_start.availability, Availability::Available);
    }

    #[test]
    fn no_match_search_has_no_results_and_an_empty_query_lists_them_again() {
        let items = vec![result("seat", "Open folder", "Selected project", true)];

        assert!(visible_results(&items, "x", &[]).is_empty());
        assert_eq!(visible_results(&items, "", &[]).len(), 1);
    }

    #[test]
    fn open_folder_palette_action_is_executable() {
        let items = app_palette_results(&fixture_snapshot(CaptureState::Populated), None, None);

        let visible = visible_results(&items, "folder", &[]);
        let open_project = visible
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("Open folder remains discoverable");
        assert_eq!(open_project.label, "Open folder");
        assert_eq!(open_project.availability, Availability::Available);
    }

    #[test]
    fn empty_palette_surfaces_running_seats_and_selected_seat_actions() {
        let snapshot = fixture_snapshot(CaptureState::Populated);
        let selected_id = snapshot.seats[0].seat;

        let items = app_palette_results(&snapshot, None, None);
        let visible = visible_results(&items, "", std::slice::from_ref(&selected_id));
        assert!(visible.iter().any(|item| {
            item.id == PaletteResultId::Seat(selected_id) && item.group == "Seats"
        }));

        let selected = app_palette_results(&snapshot, Some(selected_id), None);
        let open = selected
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat))
            .expect("Open selected seat stays discoverable");
        assert_eq!(open.availability, Availability::Available);
        assert_eq!(open.detail, snapshot.seats[0].display_name);
    }
}
