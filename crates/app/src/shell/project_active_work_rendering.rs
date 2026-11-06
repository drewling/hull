use super::project_home_rendering::{
    project_home_error_section, project_home_loading_section, project_home_section,
};
use super::{
    AppShell, BODY_SIZE, META_SIZE, ProjectHomeModel, ProjectHomeSection, SURFACE_RADIUS, Theme,
    spacing,
};
use crate::components::empty_state_note;
use gpui::prelude::FluentBuilder;
use gpui::{IntoElement, ParentElement, Styled, div, px};
use gpui_component::h_flex;
use gpui_component::{Sizable, button::Button};

pub(super) fn project_home_active_work(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    match &model.active_work {
        ProjectHomeSection::Loading => {
            project_home_loading_section("Active work", theme).into_any_element()
        }
        ProjectHomeSection::Failed(_) => {
            project_home_error_section("Active work", theme, shell).into_any_element()
        }
        ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() && !snapshot.has_more => {
            project_home_section(
                active_work_heading(snapshot.items.len(), snapshot.has_more),
                project_home_active_work_empty(theme, shell),
                theme,
            )
            .into_any_element()
        }
        ProjectHomeSection::Ready(snapshot) => project_home_section(
            active_work_heading(snapshot.items.len(), snapshot.has_more),
            project_home_active_work_rows(snapshot, model, theme),
            theme,
        )
        .into_any_element(),
    }
}

fn project_home_active_work_rows(
    snapshot: &hull_runtime::ProjectActiveWorkSnapshot,
    model: &ProjectHomeModel,
    theme: &Theme,
) -> impl IntoElement {
    let mut list = div()
        .w_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme.border)
        .rounded(px(SURFACE_RADIUS))
        .overflow_hidden();
    for (index, item) in snapshot.items.iter().enumerate() {
        list = list.child(project_home_active_work_row(index, item, model, theme));
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(list)
}

fn active_work_heading(item_count: usize, has_more: bool) -> String {
    if has_more {
        "Active work".to_owned()
    } else {
        format!("Active work · {item_count}")
    }
}

fn project_home_active_work_row(
    index: usize,
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
    theme: &Theme,
) -> impl IntoElement {
    let scope = active_work_scope_label(item, model);
    let pending = pending_obligations_label(&item.pending_obligations);
    let status_unconfirmed = model.folder_issue.is_some() || model.recovery_issue.is_some();
    let running = running_seats_label(
        &item.observed_active_seat_ids,
        &item.observed_active_seat_ids_coverage,
        &item.recorded_running_seat_ids,
        &item.recorded_running_seat_ids_coverage,
    );
    let recovery_issue = project_recovery_issue_for_item(item, model.recovery_issue);
    let status = active_work_status_label(item, recovery_issue, status_unconfirmed);
    let pending = if status == "Queued" { "" } else { &pending };
    let meta = active_work_meta(&scope, pending, &running);
    let cancellation_declaration = cancellation_declaration_label(item.cancellation.as_ref());
    let status_color = if status == "Running locally" {
        theme.status_running
    } else {
        theme.text_muted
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

/// Line 2 of an Active work row. Segments with nothing to say are dropped, so an unknown scope
/// or an empty count never shows as filler text.
fn active_work_meta(scope: &str, pending: &str, running: &str) -> String {
    const EMPTY: [&str; 5] = [
        "Project scope",
        "Scope unknown",
        "Scope unavailable",
        "Nothing queued",
        "No recorded running seats",
    ];
    [scope, pending, running]
        .into_iter()
        .filter(|segment| !segment.is_empty() && !EMPTY.contains(segment))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn cancellation_declaration_label(
    cancellation: Option<&hull_runtime::WorkCancellationRecord>,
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
    recovery_issue: Option<crate::shell::runtime_data::ProjectRecoveryIssue>,
) -> Option<crate::shell::runtime_data::ProjectRecoveryIssue> {
    let pending = matches!(
        &item.pending_obligations,
        hull_core::ViewAvailability::Available(pending) if pending.count > 0
    );
    let no_running_seats = matches!(
        &item.observed_active_seat_ids,
        hull_core::ViewAvailability::Available(seats) if seats.is_empty()
    ) && item.observed_active_seat_ids_coverage
        == hull_core::ViewAvailability::Available(());
    (pending && no_running_seats)
        .then_some(recovery_issue)
        .flatten()
}

fn active_work_scope_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
) -> String {
    let scope = match &item.scope {
        hull_core::ViewAvailability::Available(scope) => scope,
        hull_core::ViewAvailability::Unknown => return "Scope unknown".to_owned(),
        hull_core::ViewAvailability::Unavailable => return "Scope unavailable".to_owned(),
        hull_core::ViewAvailability::Unsupported => return "Scope not supported".to_owned(),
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
            .unwrap_or_else(|| "Slice scope recorded".to_owned()),
        (Some(mission_id), None) => missions
            .missions
            .iter()
            .find(|mission| mission.id == mission_id)
            .map_or_else(
                || "Mission scope recorded".to_owned(),
                |mission| mission.name.clone(),
            ),
        (None, None) => "Project scope".to_owned(),
        (None, Some(_)) => "Scope unknown".to_owned(),
    }
}

fn active_work_status_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    recovery_issue: Option<crate::shell::runtime_data::ProjectRecoveryIssue>,
    status_unconfirmed: bool,
) -> &'static str {
    let observed_running = matches!(
        &item.observed_active_seat_ids,
        hull_core::ViewAvailability::Available(seats) if !seats.is_empty()
    );
    if observed_running {
        return "Running locally";
    }
    if matches!(
        &item.recorded_running_seat_ids,
        hull_core::ViewAvailability::Available(seats) if !seats.is_empty()
    ) {
        return "Recorded as running";
    }
    if recovery_issue.is_some() {
        return "Wake admission paused";
    }
    if status_unconfirmed
        || matches!(
            item.observed_active_seat_ids,
            hull_core::ViewAvailability::Unknown
                | hull_core::ViewAvailability::Unavailable
                | hull_core::ViewAvailability::Unsupported
        )
        || item.observed_active_seat_ids_coverage != hull_core::ViewAvailability::Available(())
    {
        return "Status unknown";
    }
    if matches!(
        &item.pending_obligations,
        hull_core::ViewAvailability::Available(pending) if pending.count > 0
    ) {
        return "Queued";
    }
    "Status unknown"
}

fn scope_kind_label(scope: &hull_core::Scope) -> String {
    match (scope.mission(), scope.slice()) {
        (Some(_), Some(_)) => "Slice scope recorded".to_owned(),
        (Some(_), None) => "Mission scope recorded".to_owned(),
        (None, None) => "Project scope".to_owned(),
        (None, Some(_)) => "Scope unknown".to_owned(),
    }
}

fn pending_obligations_label(
    availability: &hull_core::ViewAvailability<hull_runtime::PendingWorkObligations>,
) -> String {
    match availability {
        hull_core::ViewAvailability::Available(pending) if pending.count == 0 => {
            "Nothing queued".to_owned()
        }
        hull_core::ViewAvailability::Available(pending) => format!(
            "{} {}",
            pending.count,
            if pending.count == 1 {
                "queued request"
            } else {
                "queued requests"
            }
        ),
        hull_core::ViewAvailability::Unknown => "Queue unknown".to_owned(),
        hull_core::ViewAvailability::Unavailable => "Queue unavailable".to_owned(),
        hull_core::ViewAvailability::Unsupported => "Queue not supported".to_owned(),
    }
}

fn running_seats_label(
    observed: &hull_core::ViewAvailability<Vec<hull_core::SeatId>>,
    observed_coverage: &hull_core::ViewAvailability<()>,
    recorded: &hull_core::ViewAvailability<Vec<hull_core::SeatId>>,
    recorded_coverage: &hull_core::ViewAvailability<()>,
) -> String {
    if let hull_core::ViewAvailability::Available(seats) = observed
        && !seats.is_empty()
    {
        let plural = if seats.len() == 1 { "seat" } else { "seats" };
        return if matches!(
            observed_coverage,
            hull_core::ViewAvailability::Available(())
        ) {
            format!("{} locally active {plural}", seats.len())
        } else {
            format!("at least {} locally active {plural}", seats.len())
        };
    }
    if let hull_core::ViewAvailability::Available(records) = recorded
        && !records.is_empty()
    {
        let plural = if records.len() == 1 { "seat" } else { "seats" };
        return if matches!(
            recorded_coverage,
            hull_core::ViewAvailability::Available(())
        ) {
            format!("{} {plural} recorded as running", records.len())
        } else {
            format!("at least {} {plural} recorded as running", records.len())
        };
    }

    match recorded_coverage {
        hull_core::ViewAvailability::Available(()) => match recorded {
            hull_core::ViewAvailability::Available(_) => "No recorded running seats".to_owned(),
            hull_core::ViewAvailability::Unknown => "Recorded run status unknown".to_owned(),
            hull_core::ViewAvailability::Unavailable => {
                "Recorded run status unavailable".to_owned()
            }
            hull_core::ViewAvailability::Unsupported => {
                "Recorded run status not supported".to_owned()
            }
        },
        hull_core::ViewAvailability::Unknown => "Recorded run status unknown".to_owned(),
        hull_core::ViewAvailability::Unavailable => "Recorded run status unavailable".to_owned(),
        hull_core::ViewAvailability::Unsupported => "Recorded run status not supported".to_owned(),
    }
}

fn project_home_active_work_empty(
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let shell = shell.clone();
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::SM))
        .child(empty_state_note(
            "Nothing active right now. Describe the work and a seat will pick it up.",
            theme,
        ))
        .child(
            Button::new("project-home-empty-new-work")
                .label("New work")
                .small()
                .on_click(move |_, window, cx| {
                    let _ = shell.update(cx, |shell, cx| shell.open_new_work(window, cx));
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_work_count_is_shown_only_when_the_result_is_complete() {
        assert_eq!(active_work_heading(3, false), "Active work · 3");
        assert_eq!(active_work_heading(3, true), "Active work");
        assert_eq!(active_work_heading(0, false), "Active work · 0");
    }

    #[test]
    fn active_work_meta_drops_segments_with_nothing_to_say() {
        assert_eq!(
            active_work_meta(
                "Scope unavailable",
                "1 queued request",
                "No recorded running seats"
            ),
            "1 queued request"
        );
        assert_eq!(
            active_work_meta(
                "Scope unknown",
                "Nothing queued",
                "No recorded running seats"
            ),
            ""
        );
        assert_eq!(
            active_work_meta("Project scope", "", "No recorded running seats"),
            ""
        );
    }

    use crate::shell::runtime_data::ProjectRecoveryIssue;
    use hull_core::{
        Actor, AttemptId, QueueItemId, RunId, SeatId, TaskId, Timestamp, ViewAvailability,
    };

    fn pending_item(
        running_seats: ViewAvailability<Vec<SeatId>>,
    ) -> hull_runtime::ProjectActiveWorkItem {
        hull_runtime::ProjectActiveWorkItem {
            task: TaskId::new(),
            title: "Continue project work".to_owned(),
            scope: ViewAvailability::Unknown,
            cancellation: None,
            observed_active_seat_ids: running_seats,
            observed_active_seat_ids_coverage: ViewAvailability::Available(()),
            recorded_running_seat_ids: ViewAvailability::Available(Vec::new()),
            recorded_running_seat_ids_coverage: ViewAvailability::Available(()),
            pending_obligations: ViewAvailability::Available(
                hull_runtime::PendingWorkObligations {
                    count: 1,
                    owner_seat_ids: Vec::new(),
                },
            ),
        }
    }

    #[test]
    fn project_recovery_pauses_only_known_pending_work_without_running_seats() {
        let issue = Some(ProjectRecoveryIssue::MissingRoot);
        let pending = pending_item(ViewAvailability::Available(Vec::new()));
        let admitted = pending_item(ViewAvailability::Available(vec![SeatId::new()]));
        let seat_state_unknown = pending_item(ViewAvailability::Unknown);
        let pending_issue = project_recovery_issue_for_item(&pending, issue);
        let admitted_issue = project_recovery_issue_for_item(&admitted, issue);
        let unknown_seat_issue = project_recovery_issue_for_item(&seat_state_unknown, issue);

        assert_eq!(
            active_work_status_label(&pending, pending_issue, false),
            "Wake admission paused"
        );
        assert_eq!(
            active_work_status_label(&admitted, admitted_issue, false),
            "Running locally"
        );
        assert_eq!(
            active_work_status_label(&admitted, admitted_issue, true),
            "Running locally"
        );
        let recorded_only = hull_runtime::ProjectActiveWorkItem {
            recorded_running_seat_ids: ViewAvailability::Available(vec![SeatId::new()]),
            observed_active_seat_ids: ViewAvailability::Unknown,
            ..pending_item(ViewAvailability::Unknown)
        };
        assert_eq!(
            active_work_status_label(&recorded_only, None, false),
            "Recorded as running"
        );
        assert_eq!(
            active_work_status_label(&seat_state_unknown, unknown_seat_issue, false),
            "Status unknown"
        );
        assert_eq!(active_work_status_label(&pending, None, false), "Queued");
        assert_eq!(
            running_seats_label(
                &ViewAvailability::Unknown,
                &ViewAvailability::Unknown,
                &ViewAvailability::Available(vec![SeatId::new()]),
                &ViewAvailability::Available(()),
            ),
            "1 seat recorded as running"
        );
    }

    #[test]
    fn unknown_recorded_coverage_never_claims_no_running_seats() {
        let item = hull_runtime::ProjectActiveWorkItem {
            observed_active_seat_ids: ViewAvailability::Available(Vec::new()),
            observed_active_seat_ids_coverage: ViewAvailability::Available(()),
            recorded_running_seat_ids: ViewAvailability::Unknown,
            recorded_running_seat_ids_coverage: ViewAvailability::Unknown,
            ..pending_item(ViewAvailability::Available(Vec::new()))
        };

        assert_eq!(
            running_seats_label(
                &item.observed_active_seat_ids,
                &item.observed_active_seat_ids_coverage,
                &item.recorded_running_seat_ids,
                &item.recorded_running_seat_ids_coverage,
            ),
            "Recorded run status unknown"
        );
    }

    #[test]
    fn cancellation_declaration_keeps_pending_and_execution_facts_separate() {
        let seat = SeatId::new();
        let item = hull_runtime::ProjectActiveWorkItem {
            cancellation: Some(hull_runtime::WorkCancellationRecord {
                revision: 7,
                reason: "The requested scope is no longer needed".to_owned(),
                actor: Actor::User,
                declared_at: Timestamp::now(),
                source_item: QueueItemId::new(),
                source_run: RunId::new(),
                source_attempt: AttemptId::new(),
                evidence: Vec::new(),
                current: true,
            }),
            ..pending_item(ViewAvailability::Available(vec![seat]))
        };

        assert_eq!(
            cancellation_declaration_label(item.cancellation.as_ref()),
            Some("Cancellation declared: The requested scope is no longer needed".to_owned())
        );
        assert_eq!(
            active_work_status_label(&item, None, false),
            "Running locally"
        );
        assert_eq!(
            pending_obligations_label(&item.pending_obligations),
            "1 queued request"
        );
        assert_eq!(
            running_seats_label(
                &item.observed_active_seat_ids,
                &item.observed_active_seat_ids_coverage,
                &item.recorded_running_seat_ids,
                &item.recorded_running_seat_ids_coverage,
            ),
            "1 locally active seat"
        );
    }

    #[test]
    fn known_local_activity_survives_unknown_other_seats() {
        let item = hull_runtime::ProjectActiveWorkItem {
            observed_active_seat_ids: ViewAvailability::Available(vec![SeatId::new()]),
            observed_active_seat_ids_coverage: ViewAvailability::Unknown,
            recorded_running_seat_ids: ViewAvailability::Available(vec![SeatId::new()]),
            recorded_running_seat_ids_coverage: ViewAvailability::Unknown,
            ..pending_item(ViewAvailability::Available(vec![SeatId::new()]))
        };

        assert_eq!(
            active_work_status_label(&item, None, false),
            "Running locally"
        );
        assert_eq!(
            running_seats_label(
                &item.observed_active_seat_ids,
                &item.observed_active_seat_ids_coverage,
                &item.recorded_running_seat_ids,
                &item.recorded_running_seat_ids_coverage,
            ),
            "at least 1 locally active seat"
        );
    }
}
