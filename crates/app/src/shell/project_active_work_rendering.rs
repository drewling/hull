use super::project_home_rendering::{
    project_home_active_work_error, project_home_raised_group, project_home_section,
};
use super::{
    AppDestination, AppShell, BODY_SIZE, META_SIZE, ProjectHomeModel, ProjectHomeRow,
    ProjectHomeSection, spacing,
};

const PROJECT_HOME_MISSION_ROW_HEIGHT: f32 = 48.0;
use crate::components::empty_state_note;
use crate::hull_row::HullRow;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{ElementExt as _, h_flex, tooltip::Tooltip};

pub(super) fn project_home_active_work(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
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
        // An idle project with missions shows no Active work heading at all.
        ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() => {
            let has_missions = matches!(
                &model.mission_tree,
                ProjectHomeSection::Ready(tree) if !tree.missions.is_empty()
            );
            (!has_missions).then(|| {
                project_home_section(
                    "Underway",
                    empty_state_note("Nothing running here yet", cx),
                    cx,
                )
                .into_any_element()
            })
        }
        ProjectHomeSection::Ready(snapshot) => Some(
            project_home_section(
                "Underway",
                project_home_active_work_rows(snapshot, model, shell, cx),
                cx,
            )
            .into_any_element(),
        ),
    }
}

/// Questions waiting on the user, first on the page. A row opens that question in the Inbox.
pub(super) fn project_home_needs_you(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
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
    let mut list = div().w_full().flex().flex_col();
    let mut rows: Vec<(ProjectHomeRow, gpui::ElementId, String, Option<String>)> = questions
        .iter()
        .map(|question| {
            let requester = match &model.seats {
                ProjectHomeSection::Ready(seats) => seats
                    .iter()
                    .find(|seat| seat.view.seat == question.request.origin.requester)
                    .map(|seat| seat.view.display_name.clone()),
                ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
            };
            (
                ProjectHomeRow::Question(question.request.id),
                format!("project-home-question-{}", question.request.id).into(),
                question.request.question.clone(),
                requester,
            )
        })
        .collect();
    if let Some(total) = model
        .exact_visible_needs_you_count()
        .filter(|total| *total > questions.len())
    {
        rows.push((
            ProjectHomeRow::Inbox,
            "project-home-inbox".into(),
            format!("{} more in Inbox", total - questions.len()),
            None,
        ));
    }
    let selection = model.selection;
    let project = model.project;
    for (index, (row, id, title, owner)) in rows.into_iter().enumerate() {
        let Some(focus) = row_focus.get(&row).cloned() else {
            continue;
        };
        let was_focused = window
            .use_keyed_state(format!("project-home-reveal-{id}"), cx, |_, _| {
                std::rc::Rc::<std::cell::Cell<bool>>::default()
            })
            .read(cx)
            .clone();
        let weak = shell.clone();
        let is_question = matches!(row, ProjectHomeRow::Question(_));
        let label = match &owner {
            Some(owner) => format!("{title}, {owner}"),
            None => title.clone(),
        };
        list = list.child(
            div()
                .w_full()
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .on_prepaint(crate::components::reveal_focused(
                    scroll.clone(),
                    focus.clone(),
                    was_focused,
                ))
                .child(
                    HullRow::new(id)
                        .track_focus(&focus)
                        .accessibility_label(label)
                        .hover_background(theme.hover)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(spacing::SM))
                        .px(px(spacing::MD))
                        .py(px(spacing::SM))
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XXXS))
                                .child(div().truncate().text_size(px(BODY_SIZE)).child(title))
                                .when_some(owner, |details, owner| {
                                    details.child(
                                        div()
                                            .truncate()
                                            .text_size(px(META_SIZE))
                                            .text_color(theme.text_muted)
                                            .child(owner),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap(px(spacing::XS))
                                .when(is_question, |end| {
                                    end.child(
                                        div()
                                            .text_size(px(BODY_SIZE))
                                            .text_color(theme.accent)
                                            .child("Answer"),
                                    )
                                })
                                .child(
                                    gpui_component::Icon::new(
                                        gpui_component::IconName::ChevronRight,
                                    )
                                    .size(px(crate::theme::ICON_SIZE)),
                                ),
                        )
                        .on_click(move |_, window, cx| {
                            // The view or window may already be closed.
                            weak.update(cx, |shell, cx| {
                                if shell.destination == AppDestination::ProjectHome
                                    && shell
                                        .project_home
                                        .as_ref()
                                        .is_some_and(|home| home.selection == selection)
                                {
                                    match row {
                                        ProjectHomeRow::Question(id) => {
                                            shell.open_notified_decision(project, id, window, cx);
                                        }
                                        _ => shell.enter_project_inbox(project, window, cx),
                                    }
                                }
                            })
                            .ok();
                        }),
                ),
        );
    }
    Some(
        project_home_section("Needs you", project_home_raised_group(list, cx), cx)
            .into_any_element(),
    )
}

/// One row per mission; the name is the link and the whole row opens the mission's scope view.
pub(super) fn project_home_missions(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    scroll: &gpui::ScrollHandle,
    row_focus: &std::collections::HashMap<ProjectHomeRow, gpui::FocusHandle>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
    let ProjectHomeSection::Ready(tree) = &model.mission_tree else {
        return None;
    };
    if tree.missions.is_empty() {
        return None;
    }
    let mut list = div().w_full().flex().flex_col();
    let selection = model.selection;
    for (index, mission) in tree.missions.iter().enumerate() {
        let scope = hull_core::Scope::new(model.project, Some(mission.id), None).ok()?;
        let weak = shell.clone();
        let waiting = mission.needs_you_count;
        let focus = row_focus.get(&ProjectHomeRow::Mission(mission.id))?.clone();
        let was_focused = window
            .use_keyed_state(
                format!("project-home-mission-reveal-{}", mission.id),
                cx,
                |_, _| std::rc::Rc::<std::cell::Cell<bool>>::default(),
            )
            .read(cx)
            .clone();
        let label = if waiting == 0 {
            mission.name.clone()
        } else {
            format!("{}, {waiting} waiting on you", mission.name)
        };
        list = list.child(
            div()
                .w_full()
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .on_prepaint(crate::components::reveal_focused(
                    scroll.clone(),
                    focus.clone(),
                    was_focused,
                ))
                .child(
                    HullRow::new(format!("project-home-mission-{}", mission.id))
                        .track_focus(&focus)
                        .accessibility_label(label)
                        .hover_background(theme.hover)
                        .w_full()
                        .h(px(PROJECT_HOME_MISSION_ROW_HEIGHT))
                        .items_center()
                        .justify_between()
                        .gap(px(spacing::SM))
                        .px(px(spacing::MD))
                        .cursor_pointer()
                        .text_size(px(BODY_SIZE))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.accent)
                                .child(mission.name.clone()),
                        )
                        .when(waiting > 0, |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_color(theme.text)
                                    .child(format!("{waiting} waiting on you")),
                            )
                        })
                        .on_click(move |_, window, cx| {
                            // The view or window may already be closed.
                            weak.update(cx, |shell, cx| {
                                if shell.destination == AppDestination::ProjectHome
                                    && shell
                                        .project_home
                                        .as_ref()
                                        .is_some_and(|home| home.selection == selection)
                                {
                                    shell.open_project_scope(scope, window, cx);
                                }
                            })
                            .ok();
                        }),
                ),
        );
    }
    Some(
        project_home_section("Missions", project_home_raised_group(list, cx), cx)
            .into_any_element(),
    )
}

fn project_home_active_work_rows(
    snapshot: &hull_runtime::ProjectActiveWorkSnapshot,
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let mut list = div().w_full().flex().flex_col();
    let visible_count = if model.active_work_expanded {
        snapshot.items.len()
    } else {
        snapshot.items.len().min(8)
    };
    for (index, item) in snapshot.items.iter().take(visible_count).enumerate() {
        list = list.child(project_home_active_work_row(index, item, model, shell, cx));
    }
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(project_home_raised_group(list, cx));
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
) -> impl IntoElement + use<> {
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
    let title_tooltip = title.clone();
    let open_seat = assigned_seat_ids(item)
        .into_iter()
        .find(|seat| seat_name(*seat).is_some());
    let (task, selection) = (item.task, model.selection);
    let weak = shell.clone();
    let mut label = format!("{title}, {status}");
    if !owner.is_empty() {
        label = format!("{title}, {owner}, {status}");
    }

    let mut row = HullRow::new(("active-work-row", index))
        .accessibility_label(label)
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .when(index > 0, |row| row.border_t_1().border_color(theme.border));
    if open_seat.is_some() {
        row = row.hover_background(theme.hover).cursor_pointer();
    }
    if let Some(seat) = open_seat {
        row = row.on_click(move |_, window, cx| {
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
        });
    }
    row.child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .child(
                div()
                    .id(("active-work-title", index))
                    .min_w_0()
                    .truncate()
                    .text_size(px(BODY_SIZE))
                    .tooltip(move |window, cx| {
                        Tooltip::new(title_tooltip.clone()).build(window, cx)
                    })
                    .child(title),
            )
            .when(!owner.is_empty(), |details| {
                details.child(
                    div()
                        .truncate()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(owner),
                )
            })
            .when_some(cancellation_declaration, |details, declaration| {
                details.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(declaration),
                )
            }),
    )
    .child(
        div()
            .id(("active-work-status", index))
            .flex_none()
            .debug_selector({
                let status = status.clone();
                move || format!("active-work-status-{status}")
            })
            .role(gpui::Role::Label)
            .aria_label(status.clone())
            .text_size(px(META_SIZE))
            .text_color(status_color)
            .child(status),
    )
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
