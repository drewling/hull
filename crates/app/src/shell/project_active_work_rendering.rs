use super::project_home_rendering::{
    project_home_active_work_error, project_home_section, scope_status,
};
use super::{
    AppDestination, AppShell, ProjectHomeModel, ProjectHomeRow, ProjectHomeSection, spacing,
};

use crate::components::{ListRow, row_list};
use crate::theme::ActiveHullTheme as _;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};

pub(super) fn project_home_active_work(
    model: &ProjectHomeModel,
    scroll: &gpui::ScrollHandle,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Option<gpui::AnyElement> {
    match &model.active_work {
        ProjectHomeSection::Loading => {
            Some(super::widgets::loading_active_work(cx).into_any_element())
        }
        ProjectHomeSection::Failed(_) => Some(
            project_home_active_work_error(
                model.selection,
                model.active_work_read,
                AppDestination::ProjectHome,
                shell,
                cx,
            )
            .into_any_element(),
        ),
        ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() => None,
        ProjectHomeSection::Ready(snapshot) => {
            let rows = project_home_active_work_rows(snapshot, model, scroll, shell, window, cx);
            Some(project_home_section("Underway", rows, cx).into_any_element())
        }
    }
}

/// Questions waiting on the user, first on the page. A row opens that question in the Inbox.
pub(super) fn project_home_needs_you(
    model: &ProjectHomeModel,
    view: &gpui::WeakEntity<super::project_home_view::ProjectHomeView>,
    scroll: &gpui::ScrollHandle,
    row_focus: &std::collections::HashMap<ProjectHomeRow, gpui::FocusHandle>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
    let questions = model.listed_questions();
    if questions.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for question in questions {
        let row = ProjectHomeRow::Question(question.request.id);
        let Some(focus) = row_focus.get(&row) else {
            continue;
        };
        let requester = match &model.seats {
            ProjectHomeSection::Ready(seats) => seats
                .iter()
                .find(|seat| seat.view.seat == question.request.origin.requester)
                .map(|seat| &seat.view),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        };
        let title = crate::components::plain_text(&question.request.question);
        let label = requester.map_or_else(
            || title.clone(),
            |seat| format!("{title}, {}", seat.display_name),
        );
        let view = view.clone();
        let mut list_row = ListRow::new(
            format!("project-home-question-{}", question.request.id),
            title,
        )
        .label(label)
        .subtitle(requester.map(|seat| seat.display_name.clone()))
        .detail(div().text_color(theme.accent).child("Answer"))
        .focus(focus)
        .on_click(move |_, cx| {
            // The view or window may already be closed.
            view.update(cx, |view, cx| view.open(row, cx)).ok();
        });
        if let Some(seat) = requester {
            list_row = list_row.icon(crate::seat_symbol::seat_glyph(
                seat.seat,
                seat.icon.as_deref(),
                &theme,
            ));
        }
        rows.push(list_row);
    }
    let inbox = ProjectHomeRow::Inbox(model.project);
    if let Some(total) = model
        .exact_visible_needs_you_count()
        .filter(|total| *total > questions.len())
        && let Some(focus) = row_focus.get(&inbox)
    {
        let view = view.clone();
        rows.push(
            ListRow::new(
                "project-home-inbox",
                format!("{} more in Inbox", total - questions.len()),
            )
            .chevron()
            .focus(focus)
            .on_click(move |_, cx| {
                view.update(cx, |view, cx| view.open(inbox, cx)).ok();
            }),
        );
    }
    let list = row_list(rows, Some(scroll), window, cx);
    Some(project_home_section("Needs you", list, cx).into_any_element())
}

/// One row per mission; the whole row opens the mission's scope view.
pub(super) fn project_home_missions(
    model: &ProjectHomeModel,
    results: Option<&gpui::Entity<super::completed_results::CompletedResults>>,
    view: &gpui::WeakEntity<super::project_home_view::ProjectHomeView>,
    scroll: &gpui::ScrollHandle,
    row_focus: &std::collections::HashMap<ProjectHomeRow, gpui::FocusHandle>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Option<gpui::AnyElement> {
    let ProjectHomeSection::Ready(tree) = &model.mission_tree else {
        return None;
    };
    if tree.missions.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for mission in &tree.missions {
        let view = view.clone();
        let row = ProjectHomeRow::Mission(mission.id);
        let focus = row_focus.get(&row)?;
        let scope = hull_core::Scope::new(model.project, Some(mission.id), None).ok()?;
        let status = scope_status(model, scope, mission.needs_you_count, results, cx);
        let label = status.as_ref().map_or_else(
            || mission.name.clone(),
            |status| format!("{}, {status}", mission.name),
        );
        let list_row = ListRow::new(
            format!("project-home-mission-{}", mission.id),
            mission.name.clone(),
        )
        .label(label)
        .subtitle(mission.goal.clone().filter(|goal| !goal.trim().is_empty()))
        .focus(focus)
        .on_click(move |_, cx| {
            // The view or window may already be closed.
            view.update(cx, |view, cx| view.open(row, cx)).ok();
        });
        rows.push(match status {
            Some(status) => list_row.detail(status),
            None => list_row,
        });
    }
    let list = row_list(rows, Some(scroll), window, cx);
    Some(project_home_section("Missions", list, cx).into_any_element())
}

fn project_home_active_work_rows(
    snapshot: &hull_runtime::ProjectActiveWorkSnapshot,
    model: &ProjectHomeModel,
    scroll: &gpui::ScrollHandle,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> gpui::Div {
    let visible_count = if model.active_work_expanded {
        snapshot.items.len()
    } else {
        snapshot.items.len().min(8)
    };
    let rows = snapshot
        .items
        .iter()
        .take(visible_count)
        .enumerate()
        .map(|(index, item)| project_home_active_work_row(index, item, model, shell, cx))
        .collect();
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(row_list(rows, Some(scroll), window, cx));
    if snapshot.items.len() > 8 {
        let weak = shell.clone();
        let selection = model.selection;
        let expanded = model.active_work_expanded;
        let label = if expanded {
            "Show fewer".to_owned()
        } else {
            format!("Show all {}", snapshot.items.len())
        };
        content = content.child(
            crate::components::action_button(
                format!("project-home-active-work-expand-{}-{expanded}", selection.project()),
                crate::components::ActionVariant::Quiet,
                crate::components::ActionSize::Small,
            )
            .label(label)
            .on_click(move |_, _, cx| {
                // The view or window may already be closed.
                weak.update(cx, |shell, cx| {
                    if shell.destination == AppDestination::ProjectHome
                        && let Some(home) = shell.project_home.as_mut()
                        && home.selection == selection
                        && home.active_work_expanded == expanded
                        && matches!(&home.active_work, ProjectHomeSection::Ready(work) if work.items.len() > 8)
                    {
                        home.active_work_expanded = !expanded;
                        cx.notify();
                    }
                })
                .ok();
            }),
        );
    }
    content
}

pub(super) fn project_home_active_work_row(
    index: usize,
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> ListRow {
    let theme = cx.hull_theme();
    let status_unconfirmed = model.folder_issue.is_some() || model.recovery_issue.is_some();
    let seat_name = |seat_id| match &model.seats {
        ProjectHomeSection::Ready(seats) => seats
            .iter()
            .find(|seat| seat.view.seat == seat_id)
            .map(|seat| seat.view.display_name.clone()),
        ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
    };
    let owner = running_seats_label(item, seat_name);
    let recovery_issue = project_recovery_issue_for_item(item, model.recovery_issue);
    let last_seen_age = recorded_running_last_seen_age(item, model);
    let seat_statuses = match &model.seats {
        ProjectHomeSection::Ready(seats) => seats
            .iter()
            .filter(|seat| assigned_seat_ids(item).contains(&seat.view.seat))
            .map(|seat| model.seat_status(seat))
            .collect::<Vec<_>>(),
        ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => Vec::new(),
    };
    use crate::project_home::ProjectSeatStatus;
    let observed_running = matches!((&model.seats, &item.observed_active_seat_ids),
        (ProjectHomeSection::Ready(seats), Ok(ids)) if seats.iter().any(|seat|
            ids.contains(&seat.view.seat) && model.seat_status(seat) == ProjectSeatStatus::Running));
    let queued = matches!(&item.pending_obligations, Ok(pending) if pending.count > 0);
    let status = if observed_running {
        "Running".to_owned()
    } else if recovery_issue.is_some() {
        "Paused".to_owned()
    } else if queued {
        "Queued".to_owned()
    } else if status_unconfirmed {
        "Status unknown".to_owned()
    } else if seat_statuses.contains(&ProjectSeatStatus::Waiting) {
        "Waiting on you".to_owned()
    } else if seat_statuses.contains(&ProjectSeatStatus::Failed) {
        "Failed".to_owned()
    } else if seat_statuses.contains(&ProjectSeatStatus::Interrupted) {
        "Interrupted".to_owned()
    } else if !seat_statuses.is_empty() {
        "Status unknown".to_owned()
    } else {
        active_work_status_label(
            item,
            recovery_issue,
            status_unconfirmed,
            last_seen_age.as_deref(),
        )
    };
    let cancellation_declaration = cancellation_declaration_label(item.cancellation.as_ref());
    let status_color = match status.as_str() {
        "Running" => theme.status_running,
        "Waiting on you" | "Queued" | "Paused" | "Interrupted" => theme.status_waiting,
        "Failed" => theme.status_error,
        _ => theme.text_muted,
    };
    let title = item.title.clone();
    let open_seat = assigned_seat_ids(item)
        .into_iter()
        .find(|seat| seat_name(*seat).is_some());
    let (task, selection) = (item.task, model.selection);
    let weak = shell.clone();
    let mut label = format!("{title}, {status}");
    if !owner.is_empty() {
        label = format!("{title}, {owner}, {status}");
    }
    let subtitle = [
        (!owner.is_empty()).then_some(owner),
        cancellation_declaration,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    let mut row = ListRow::new(("active-work-row", index), title)
        .label(label)
        .subtitle((!subtitle.is_empty()).then_some(subtitle))
        .detail(
            div()
                .id(("active-work-status", index))
                .debug_selector({
                    let status = status.clone();
                    move || format!("active-work-status-{status}")
                })
                .role(gpui::Role::Label)
                .aria_label(status.clone())
                .text_color(status_color)
                .child(status),
        );
    let Some(seat) = open_seat else {
        return row;
    };
    if let ProjectHomeSection::Ready(seats) = &model.seats
        && let Some(view) = seats.iter().find(|candidate| candidate.view.seat == seat)
    {
        row = row.icon(crate::seat_symbol::seat_glyph(
            seat,
            view.view.icon.as_deref(),
            &theme,
        ));
    }
    row.on_click(move |window, cx| {
        // The view or window may already be closed.
        weak.update(cx, |shell, cx| {
            if shell.destination == AppDestination::ProjectHome
                && shell
                    .project_home
                    .as_ref()
                    .is_some_and(|home| home.selection == selection)
            {
                shell.open_seat(seat, Some(task), window, cx);
            }
        })
        .ok();
    })
}

fn cancellation_declaration_label(
    cancellation: Option<&hull_core::WorkCancellationRecord>,
) -> Option<String> {
    let record = cancellation.filter(|record| record.current)?;
    let reason = record.reason.trim();
    Some(if reason.is_empty() {
        "Cancellation declared".to_owned()
    } else {
        format!("Cancellation declared: {reason}")
    })
}

fn project_recovery_issue_for_item(
    item: &hull_runtime::ProjectActiveWorkItem,
    recovery_issue: Option<crate::runtime_data::ProjectRecoveryIssue>,
) -> Option<crate::runtime_data::ProjectRecoveryIssue> {
    let pending = matches!(
        &item.pending_obligations,
        Ok(pending) if pending.count > 0
    );
    let no_running_seats = matches!(
        &item.observed_active_seat_ids,
        Ok(seats) if seats.is_empty()
    ) && item.observed_active_seat_ids_coverage == Ok(());
    (pending && no_running_seats)
        .then_some(recovery_issue)
        .flatten()
}

fn active_work_status_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    recovery_issue: Option<crate::runtime_data::ProjectRecoveryIssue>,
    status_unconfirmed: bool,
    last_seen_age: Option<&str>,
) -> String {
    let observed_running = matches!(
        &item.observed_active_seat_ids,
        Ok(seats) if !seats.is_empty()
    );
    if observed_running {
        return "Running".to_owned();
    }
    if matches!(
        &item.recorded_running_seat_ids,
        Ok(seats) if !seats.is_empty()
    ) {
        return match last_seen_age {
            Some("now") => "Running (last seen just now)".to_owned(),
            Some(age) => format!("Running (last seen {age} ago)"),
            None => "Running (last seen time unavailable)".to_owned(),
        };
    }
    if recovery_issue.is_some() {
        return "Paused".to_owned();
    }
    if status_unconfirmed
        || matches!(
            item.observed_active_seat_ids,
            Err(hull_core::ViewError::Unknown)
                | Err(hull_core::ViewError::Unavailable)
                | Err(hull_core::ViewError::Unsupported)
        )
        || item.observed_active_seat_ids_coverage != Ok(())
    {
        return "Status unknown".to_owned();
    }
    if matches!(
        &item.pending_obligations,
        Ok(pending) if pending.count > 0
    ) {
        return "Queued".to_owned();
    }
    "Status unknown".to_owned()
}

fn recorded_running_last_seen_age(
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
) -> Option<String> {
    let Ok(recorded_seat_ids) = &item.recorded_running_seat_ids else {
        return None;
    };
    let ProjectHomeSection::Ready(seats) = &model.seats else {
        return None;
    };

    let latest_activity = recorded_seat_ids
        .iter()
        .filter_map(|seat_id| {
            seats
                .iter()
                .find(|seat| seat.view.seat == *seat_id)
                .and_then(|seat| match seat.view.last_activity {
                    hull_core::LastActivity::At(timestamp) => Some(timestamp),
                    hull_core::LastActivity::NeverActive | hull_core::LastActivity::Unknown => None,
                })
        })
        .max_by_key(|timestamp| timestamp.as_utc())?;

    Some(crate::format::relative_age_since(latest_activity))
}

/// Seats responsible for the task: running ones, else recorded ones, plus owners of queued work.
fn assigned_seat_ids(item: &hull_runtime::ProjectActiveWorkItem) -> Vec<hull_core::SeatId> {
    let mut assigned_seats = match &item.observed_active_seat_ids {
        Ok(seats) if !seats.is_empty() => seats.clone(),
        _ => match &item.recorded_running_seat_ids {
            Ok(seats) if !seats.is_empty() => seats.clone(),
            _ => Vec::new(),
        },
    };
    if let Ok(pending) = &item.pending_obligations {
        for seat_id in &pending.owner_seat_ids {
            if !assigned_seats.contains(seat_id) {
                assigned_seats.push(*seat_id);
            }
        }
    }
    assigned_seats
}

fn running_seats_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    mut seat_name: impl FnMut(hull_core::SeatId) -> Option<String>,
) -> String {
    let assigned_seats = assigned_seat_ids(item);
    if assigned_seats.is_empty() {
        return String::new();
    }

    let mut seen_seats = Vec::new();
    let mut names = Vec::new();
    for seat_id in assigned_seats {
        if seen_seats.contains(&seat_id) {
            continue;
        }
        seen_seats.push(seat_id);
        if let Some(name) = seat_name(seat_id) {
            let name = name.trim();
            if !name.is_empty() {
                names.push(name.to_owned());
            }
        }
    }

    let mut name_counts = std::collections::HashMap::new();
    for name in &names {
        *name_counts.entry(name.clone()).or_insert(0_usize) += 1;
    }
    let mut name_indexes = std::collections::HashMap::new();
    names
        .into_iter()
        .map(|name| {
            if name_counts.get(&name).is_some_and(|count| *count > 1) {
                let index = name_indexes.entry(name.clone()).or_insert(0_usize);
                *index += 1;
                format!("{name} {}", *index)
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests;
