use super::project_home_rendering::{
    project_home_error_section, project_home_loading_section, project_home_raised_group,
};
use super::{
    AppShell, BODY_SIZE, META_SIZE, ProjectHomeModel, ProjectHomeSection, SURFACE_RADIUS, spacing,
};
use crate::components::empty_state_note;
use crate::components::section_heading;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Sizable, h_flex};

pub(super) fn project_home_active_work(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    match &model.active_work {
        ProjectHomeSection::Loading => {
            project_home_loading_section("Active work", 3, cx).into_any_element()
        }
        ProjectHomeSection::Failed(_) => {
            project_home_error_section("Active work", shell, cx).into_any_element()
        }
        ProjectHomeSection::Ready(snapshot) => {
            let missions = mission_rows(model, shell, cx);
            let content = if snapshot.items.is_empty() && missions.is_none() {
                empty_state_note("Nothing running here yet", cx).into_any_element()
            } else {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .when(!snapshot.items.is_empty(), |content| {
                        content.child(project_home_active_work_rows(snapshot, model, shell, cx))
                    })
                    .when_some(missions, ParentElement::child)
                    .into_any_element()
            };
            active_work_section(
                active_work_heading(snapshot.items.len(), false),
                content,
                cx,
            )
            .into_any_element()
        }
    }
}

/// One row per mission, so a mission opens its scope view without a sidebar tree.
fn mission_rows(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
    let ProjectHomeSection::Ready(tree) = &model.mission_tree else {
        return None;
    };
    if tree.missions.is_empty() {
        return None;
    }
    let mut list = div().w_full().flex().flex_col();
    for (index, mission) in tree.missions.iter().enumerate() {
        let scope = hull_core::Scope::new(model.project, Some(mission.id), None).ok()?;
        let weak = shell.clone();
        let waiting = mission.needs_you_count;
        list = list.child(
            h_flex()
                .id(format!("project-home-mission-{}", mission.id))
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(spacing::SM))
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .cursor_pointer()
                .hover(|row| row.bg(theme.hover))
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(BODY_SIZE))
                        .child(format!("Mission: {}", mission.name)),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(if waiting == 0 {
                            "Open".to_owned()
                        } else {
                            format!("{waiting} waiting on you")
                        }),
                )
                .on_click(move |_, _, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, |shell, cx| shell.open_project_scope(scope, cx))
                        .ok();
                }),
        );
    }
    Some(project_home_raised_group(list, cx).into_any_element())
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
        list = list.child(project_home_active_work_row(index, item, model, cx));
    }
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(project_home_raised_group(list, cx));
    if snapshot.items.len() > 8 {
        let weak = shell.clone();
        let label = if model.active_work_expanded {
            "Show fewer".to_owned()
        } else {
            format!("Show all {}", snapshot.items.len())
        };
        content = content.child(
            Button::new("project-home-active-work-show-all")
                .label(label)
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, |shell, cx| {
                        if let Some(home) = shell.project_home.as_mut() {
                            home.active_work_expanded = !home.active_work_expanded;
                        }
                        cx.notify();
                    })
                    .ok();
                }),
        );
    }
    content
}

fn active_work_section(
    title: String,
    content: impl IntoElement,
    cx: &gpui::App,
) -> impl IntoElement {
    let heading = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .child(section_heading(title, None, cx));
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(heading)
        .child(content)
}

fn active_work_heading(item_count: usize, _has_more: bool) -> String {
    format!("Active work · {item_count}")
}

pub(super) fn project_home_active_work_row(
    index: usize,
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let scope = active_work_scope_label(item, model);
    let pending = pending_obligations_label(&item.pending_obligations);
    let status_unconfirmed = model.folder_issue.is_some() || model.recovery_issue.is_some();
    let running = running_seats_label(item, |seat_id| match &model.seats {
        ProjectHomeSection::Ready(seats) => seats
            .iter()
            .find(|seat| seat.view.seat == seat_id)
            .map(|seat| match crate::format::usage_label(&seat.view.usage) {
                Some(usage) => format!("{} ({usage})", seat.view.display_name),
                None => seat.view.display_name.clone(),
            }),
        ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
    });
    let meta = active_work_meta(&scope, &pending, &running);
    let recovery_issue = project_recovery_issue_for_item(item, model.recovery_issue);
    let last_seen_age = recorded_running_last_seen_age(item, model);
    let seat_statuses = match &model.seats {
        ProjectHomeSection::Ready(seats) => seats
            .iter()
            .filter(|seat| {
                item.observed_active_seat_ids
                    .as_ref()
                    .is_ok_and(|ids| ids.contains(&seat.view.seat))
                    || item
                        .recorded_running_seat_ids
                        .as_ref()
                        .is_ok_and(|ids| ids.contains(&seat.view.seat))
                    || item
                        .pending_obligations
                        .as_ref()
                        .is_ok_and(|pending| pending.owner_seat_ids.contains(&seat.view.seat))
            })
            .map(|seat| model.seat_status(seat))
            .collect::<Vec<_>>(),
        ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => Vec::new(),
    };
    use crate::project_home::ProjectSeatStatus;
    let observed_running = matches!((&model.seats, &item.observed_active_seat_ids),
        (ProjectHomeSection::Ready(seats), Ok(ids)) if seats.iter().any(|seat|
            ids.contains(&seat.view.seat) && model.seat_status(seat) == ProjectSeatStatus::Running));
    let waiting_to_start = matches!(&item.pending_obligations, Ok(pending) if pending.count > 0);
    let status = if observed_running {
        "Running".to_owned()
    } else if recovery_issue.is_some() {
        "Paused".to_owned()
    } else if waiting_to_start {
        "Waiting to start".to_owned()
    } else if status_unconfirmed {
        "Status unknown".to_owned()
    } else if seat_statuses.contains(&ProjectSeatStatus::Waiting) {
        "Waiting on you".to_owned()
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
        "Waiting on you" | "Waiting to start" | "Paused" => theme.status_waiting,
        "Unknown" | "Status unknown" => theme.text_muted,
        _ => active_work_status_color(item, recovery_issue, status_unconfirmed, cx),
    };
    let title = item.title.clone();

    h_flex()
        .w_full()
        .items_start()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .when(index > 0, |row| row.border_t_1().border_color(theme.border))
        .child(
            div()
                .mt(px(spacing::XXS + spacing::XXXS))
                .size(px(spacing::XS))
                .rounded(px(SURFACE_RADIUS))
                .bg(status_color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap(px(spacing::SM))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(BODY_SIZE))
                                .child(title),
                        )
                        .child(
                            div()
                                .id(("active-work-status", index))
                                .debug_selector({
                                    let status = status.clone();
                                    move || format!("active-work-status-{status}")
                                })
                                .role(gpui::Role::Label)
                                .aria_label(status.clone())
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(status),
                        ),
                )
                .when(!meta.is_empty(), |details| {
                    details.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(meta),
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
}

/// Line 2 of an Active work row. Segments with nothing to say are dropped, so unknown scope or
/// missing assigned-seat names never show as filler text.
fn active_work_meta(scope: &str, pending: &str, running: &str) -> String {
    const EMPTY: [&str; 3] = ["Scope unknown", "Scope unavailable", "Nothing waiting"];
    [scope, pending, running]
        .into_iter()
        .filter(|segment| !segment.is_empty() && !EMPTY.contains(segment))
        .collect::<Vec<_>>()
        .join(" · ")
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

fn active_work_scope_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
) -> String {
    let scope = match &item.scope {
        Some(scope) => scope,
        None => return "Scope unavailable".to_owned(),
    };
    if scope.project() != model.project {
        return "Scope unknown".to_owned();
    }
    let ProjectHomeSection::Ready(missions) = &model.mission_tree else {
        return scope_kind_label(scope);
    };
    if missions.project != model.project {
        return scope_kind_label(scope);
    }
    match (scope.mission(), scope.slice()) {
        (Some(mission_id), Some(slice_id)) => missions
            .missions
            .iter()
            .find(|mission| mission.id == mission_id)
            .and_then(|mission| {
                mission
                    .slices
                    .iter()
                    .find(|slice| slice.id == slice_id)
                    .map(|slice| format!("{} · {}", mission.name, slice.name))
            })
            .unwrap_or_else(|| "Slice".to_owned()),
        (Some(mission_id), None) => missions
            .missions
            .iter()
            .find(|mission| mission.id == mission_id)
            .map_or_else(|| "Mission".to_owned(), |mission| mission.name.clone()),
        (None, None) => "Project".to_owned(),
        (None, Some(_)) => "Scope unknown".to_owned(),
    }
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
        return "Waiting to start".to_owned();
    }
    "Status unknown".to_owned()
}

fn active_work_status_color(
    item: &hull_runtime::ProjectActiveWorkItem,
    recovery_issue: Option<crate::runtime_data::ProjectRecoveryIssue>,
    status_unconfirmed: bool,
    cx: &gpui::App,
) -> gpui::Rgba {
    let theme = cx.hull_theme();
    if matches!(
        &item.observed_active_seat_ids,
        Ok(seats) if !seats.is_empty()
    ) {
        return theme.status_running;
    }
    if matches!(
        &item.recorded_running_seat_ids,
        Ok(seats) if !seats.is_empty()
    ) {
        return theme.text_muted;
    }
    if recovery_issue.is_some() {
        return theme.status_waiting;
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
        return theme.text_muted;
    }
    if matches!(
        &item.pending_obligations,
        Ok(pending) if pending.count > 0
    ) {
        return theme.status_waiting;
    }
    theme.text_muted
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

fn scope_kind_label(scope: &hull_core::Scope) -> String {
    match (scope.mission(), scope.slice()) {
        (Some(_), Some(_)) => "Slice".to_owned(),
        (Some(_), None) => "Mission".to_owned(),
        (None, None) => "Project".to_owned(),
        (None, Some(_)) => "Scope unknown".to_owned(),
    }
}

fn pending_obligations_label(
    availability: &Result<hull_core::PendingWorkObligations, hull_core::ViewError>,
) -> String {
    match availability {
        Ok(pending) if pending.count == 0 => "Nothing waiting".to_owned(),
        Ok(pending) => format!("{} waiting to start", pending.count),
        Err(hull_core::ViewError::Unknown) => "Waiting work unknown".to_owned(),
        Err(hull_core::ViewError::Unavailable) => "Waiting work unavailable".to_owned(),
        Err(hull_core::ViewError::Unsupported) => "Waiting work not supported".to_owned(),
    }
}

fn running_seats_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    mut seat_name: impl FnMut(hull_core::SeatId) -> Option<String>,
) -> String {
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
mod tests {
    use super::*;

    #[test]
    fn active_work_heading_shows_item_total() {
        assert_eq!(active_work_heading(3, false), "Active work · 3");
        assert_eq!(active_work_heading(3, true), "Active work · 3");
        assert_eq!(active_work_heading(0, false), "Active work · 0");
    }

    #[test]
    fn active_work_meta_drops_segments_with_nothing_to_say() {
        assert_eq!(
            active_work_meta("Scope unavailable", "1 waiting to start", ""),
            "1 waiting to start"
        );
        assert_eq!(active_work_meta("Scope unknown", "Nothing waiting", ""), "");
    }

    use crate::runtime_data::ProjectRecoveryIssue;
    use hull_core::{Actor, AttemptId, RunId, SeatId, TaskId, Timestamp, ViewError};

    fn pending_item(
        running_seats: Result<Vec<SeatId>, ViewError>,
    ) -> hull_runtime::ProjectActiveWorkItem {
        hull_runtime::ProjectActiveWorkItem {
            task: TaskId::new(),
            work_order: 0,
            work_order_revision: 1,
            title: "Continue project work".to_owned(),
            scope: None,
            cancellation: None,
            observed_active_seat_ids: running_seats,
            observed_active_seat_ids_coverage: Ok(()),
            recorded_running_seat_ids: Ok(Vec::new()),
            recorded_running_seat_ids_coverage: Ok(()),
            pending_obligations: Ok(hull_core::PendingWorkObligations {
                count: 1,
                owner_seat_ids: Vec::new(),
            }),
        }
    }

    struct StatusHarness {
        item: hull_runtime::ProjectActiveWorkItem,
        model: ProjectHomeModel,
    }

    impl gpui::Render for StatusHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            project_home_active_work_row(0, &self.item, &self.model, cx)
        }
    }

    #[gpui::test]
    fn waiting_work_does_not_inherit_an_owners_other_running_task(cx: &mut gpui::TestAppContext) {
        use crate::project_home::ProjectHomeSeat;
        cx.update(crate::theme::init_test_app);
        let project = hull_core::ProjectId::new();
        let mut seat =
            crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated)
                .seats
                .remove(0);
        seat.project = project;
        let mut item = pending_item(Ok(Vec::new()));
        item.pending_obligations = Ok(hull_core::PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![seat.seat],
        });
        let mut model = ProjectHomeModel::new(
            crate::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new()),
            "Project",
        );
        model.seats = ProjectHomeSection::Ready(vec![ProjectHomeSeat {
            view: seat,
            role: None,
            pod: None,
        }]);
        let (view, window) = cx.add_window_view(move |_, _| StatusHarness { item, model });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            window
                .debug_bounds("active-work-status-Waiting to start")
                .is_some()
        );
        assert!(window.debug_bounds("active-work-status-Running").is_none());
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.item.observed_active_seat_ids = Err(ViewError::Unknown);
                view.item.observed_active_seat_ids_coverage = Err(ViewError::Unknown);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        assert!(
            window
                .debug_bounds("active-work-status-Waiting to start")
                .is_some()
        );
    }

    #[test]
    fn project_recovery_pauses_only_known_pending_work_without_running_seats() {
        let issue = Some(ProjectRecoveryIssue::MissingRoot);
        let pending = pending_item(Ok(Vec::new()));
        let admitted = pending_item(Ok(vec![SeatId::new()]));
        let seat_state_unknown = pending_item(Err(ViewError::Unknown));
        let pending_issue = project_recovery_issue_for_item(&pending, issue);
        let admitted_issue = project_recovery_issue_for_item(&admitted, issue);
        let unknown_seat_issue = project_recovery_issue_for_item(&seat_state_unknown, issue);

        assert_eq!(
            active_work_status_label(&pending, pending_issue, false, None),
            "Paused"
        );
        assert_eq!(
            active_work_status_label(&admitted, admitted_issue, false, None),
            "Running"
        );
        assert_eq!(
            active_work_status_label(&admitted, admitted_issue, true, Some("5m")),
            "Running"
        );
        let recorded_seat = SeatId::new();
        let recorded_only = hull_runtime::ProjectActiveWorkItem {
            recorded_running_seat_ids: Ok(vec![recorded_seat]),
            observed_active_seat_ids: Err(ViewError::Unknown),
            ..pending_item(Err(ViewError::Unknown))
        };
        assert_eq!(
            active_work_status_label(&recorded_only, None, false, Some("5m")),
            "Running (last seen 5m ago)"
        );
        assert_eq!(
            active_work_status_label(&recorded_only, None, false, None),
            "Running (last seen time unavailable)"
        );
        assert_eq!(
            active_work_status_label(&seat_state_unknown, unknown_seat_issue, false, None),
            "Status unknown"
        );
        assert_eq!(
            active_work_status_label(&pending, None, false, None),
            "Waiting to start"
        );
        assert_eq!(
            running_seats_label(&recorded_only, |seat_id| {
                (seat_id == recorded_seat).then(|| "Builder".to_owned())
            }),
            "Builder"
        );
    }

    #[gpui::test]
    fn active_work_colors_confirmed_statuses_and_mutes_stale_or_unknown_ones(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::for_appearance(
                gpui::WindowAppearance::Light,
                false,
            ));
            let theme = cx.hull_theme();
            let pending = pending_item(Ok(Vec::new()));
            let running = pending_item(Ok(vec![SeatId::new()]));
            let paused = Some(ProjectRecoveryIssue::MissingRoot);
            let recorded_only = hull_runtime::ProjectActiveWorkItem {
                recorded_running_seat_ids: Ok(vec![SeatId::new()]),
                ..pending_item(Ok(Vec::new()))
            };
            let unknown = pending_item(Err(ViewError::Unknown));

            assert_eq!(
                active_work_status_color(&running, None, false, cx),
                theme.status_running
            );
            assert_eq!(
                active_work_status_color(&pending, None, false, cx),
                theme.status_waiting
            );
            assert_eq!(
                active_work_status_color(&pending, paused, false, cx),
                theme.status_waiting
            );
            assert_eq!(
                active_work_status_color(&recorded_only, None, false, cx),
                theme.text_muted
            );
            assert_eq!(
                active_work_status_color(&unknown, None, false, cx),
                theme.text_muted
            );
        });
    }

    #[test]
    fn missing_assigned_seats_add_no_active_work_metadata() {
        let item = hull_runtime::ProjectActiveWorkItem {
            observed_active_seat_ids: Ok(Vec::new()),
            observed_active_seat_ids_coverage: Ok(()),
            recorded_running_seat_ids: Err(ViewError::Unknown),
            recorded_running_seat_ids_coverage: Err(ViewError::Unknown),
            ..pending_item(Ok(Vec::new()))
        };

        assert_eq!(
            active_work_meta(
                "Scope unknown",
                "Nothing waiting",
                &running_seats_label(&item, |_| None)
            ),
            ""
        );
    }

    #[test]
    fn pending_work_owner_name_is_shown_when_no_seat_is_running() {
        let owner = SeatId::new();
        let item = hull_runtime::ProjectActiveWorkItem {
            pending_obligations: Ok(hull_core::PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![owner],
            }),
            ..pending_item(Ok(Vec::new()))
        };

        assert_eq!(
            running_seats_label(&item, |seat_id| {
                (seat_id == owner).then(|| "Reviewer".to_owned())
            }),
            "Reviewer"
        );
    }

    #[test]
    fn assigned_seat_names_are_deduplicated_and_disambiguated() {
        let first = SeatId::new();
        let second = SeatId::new();
        let recorded_only = SeatId::new();
        let item = hull_runtime::ProjectActiveWorkItem {
            recorded_running_seat_ids: Ok(vec![recorded_only]),
            ..pending_item(Ok(vec![first, first, second]))
        };

        assert_eq!(
            running_seats_label(&item, |seat_id| {
                if seat_id == first || seat_id == second {
                    Some("Builder".to_owned())
                } else {
                    Some("Not assigned".to_owned())
                }
            }),
            "Builder 1, Builder 2"
        );
    }

    #[test]
    fn cancellation_declaration_keeps_pending_and_execution_facts_separate() {
        let seat = SeatId::new();
        let item = hull_runtime::ProjectActiveWorkItem {
            cancellation: Some(hull_core::WorkCancellationRecord {
                revision: 7,
                reason: "The requested scope is no longer needed".to_owned(),
                actor: Actor::User,
                declared_at: Timestamp::now(),
                source_task: TaskId::new(),
                source_run: RunId::new(),
                source_attempt: AttemptId::FIRST,
                evidence: Vec::new(),
                current: true,
            }),
            ..pending_item(Ok(vec![seat]))
        };

        assert_eq!(
            cancellation_declaration_label(item.cancellation.as_ref()),
            Some("Cancellation declared: The requested scope is no longer needed".to_owned())
        );
        assert_eq!(
            active_work_status_label(&item, None, false, None),
            "Running"
        );
        assert_eq!(
            pending_obligations_label(&item.pending_obligations),
            "1 waiting to start"
        );
        assert_eq!(
            running_seats_label(&item, |seat_id| {
                (seat_id == seat).then(|| "Builder".to_owned())
            }),
            "Builder"
        );
    }

    #[test]
    fn known_local_activity_survives_unknown_other_seats() {
        let seat = SeatId::new();
        let item = hull_runtime::ProjectActiveWorkItem {
            observed_active_seat_ids: Ok(vec![seat]),
            observed_active_seat_ids_coverage: Err(ViewError::Unknown),
            recorded_running_seat_ids: Ok(vec![seat]),
            recorded_running_seat_ids_coverage: Err(ViewError::Unknown),
            ..pending_item(Ok(vec![seat]))
        };

        assert_eq!(
            active_work_status_label(&item, None, false, Some("3m")),
            "Running"
        );
        assert_eq!(
            running_seats_label(&item, |seat_id| {
                (seat_id == seat).then(|| "Builder".to_owned())
            }),
            "Builder"
        );
    }
}
