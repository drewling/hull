use super::*;
use crate::hull_row::HullRow;
use crate::theme::ActiveHullTheme as _;

const PROJECT_SCOPE_SLICE_ROW_HEIGHT: f32 = 52.0;

pub(super) fn project_scope_slices(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    results: Option<&gpui::Entity<super::completed_results::CompletedResults>>,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
    let model = model.filter(|model| model.project == scope.project())?;
    let ProjectHomeSection::Ready(snapshot) = &model.mission_tree else {
        return None;
    };
    if snapshot.project != scope.project() {
        return None;
    }

    let mission_id = scope.mission()?;
    let mission = snapshot
        .missions
        .iter()
        .find(|mission| mission.id == mission_id)?;
    if mission.slices.is_empty() {
        return None;
    }
    let mut rows = div().w_full().flex().flex_col();
    for slice in &mission.slices {
        let Ok(slice_scope) =
            hull_core::Scope::new(scope.project(), Some(mission_id), Some(slice.id))
        else {
            continue;
        };
        let waiting = slice.needs_you_count;
        let summary = super::project_home_rendering::scope_summary(model, slice_scope, results, cx);
        let goal = summary.as_deref();
        let accessible_label = if waiting == 0 {
            goal.map_or_else(
                || format!("Open slice {}", slice.name),
                |goal| format!("Open slice {}, {goal}", slice.name),
            )
        } else {
            format!("Open slice {}, {waiting} waiting on you", slice.name)
        };
        let weak = shell.clone();
        let focus = window
            .use_keyed_state(
                format!("project-scope-slice-focus-{}", slice.id),
                cx,
                |_, cx| cx.focus_handle().tab_stop(true),
            )
            .read(cx)
            .clone();
        let row = HullRow::new(format!("project-scope-slice-open-{}", slice.id))
            .track_focus(&focus)
            .w_full()
            .h(px(PROJECT_SCOPE_SLICE_ROW_HEIGHT))
            .items_center()
            .text_size(px(BODY_SIZE))
            .accessibility_label(accessible_label)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::XS))
                    .px(px(spacing::MD))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(theme.accent)
                                    .child(slice.name.clone()),
                            )
                            .when_some(goal, |content, goal| {
                                content.child(
                                    div()
                                        .truncate()
                                        .text_size(px(META_SIZE))
                                        .text_color(theme.text_muted)
                                        .child(goal.to_owned()),
                                )
                            }),
                    )
                    .when(waiting > 0, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(format!("{waiting} waiting on you")),
                        )
                    }),
            )
            .on_click(move |_, window, cx| {
                // The view or window may already be closed.
                weak.update(cx, |shell, cx| {
                    if shell.destination == AppDestination::ProjectScope(scope) {
                        shell
                            .project_home_view
                            .update(cx, |view, _| view.slice_focus = Some(focus.clone()));
                        shell.open_project_scope(slice_scope, window, cx);
                    }
                })
                .ok();
            });
        rows = rows.child(
            div()
                .id(format!("project-scope-slice-row-{}", slice.id))
                .w_full()
                .child(row),
        );
    }

    Some(super::project_home_rendering::project_home_section("Slices", rows, cx).into_any_element())
}
