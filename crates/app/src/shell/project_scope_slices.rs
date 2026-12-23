use super::*;
use crate::components::{ListRow, row_list};

pub(super) fn project_scope_slices(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    results: Option<&gpui::Entity<super::completed_results::CompletedResults>>,
    scroll: &gpui::ScrollHandle,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Option<gpui::AnyElement> {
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
    let mut rows = Vec::new();
    for slice in &mission.slices {
        let Ok(slice_scope) =
            hull_core::Scope::new(scope.project(), Some(mission_id), Some(slice.id))
        else {
            continue;
        };
        let status = super::project_home_rendering::scope_status(
            model,
            slice_scope,
            slice.needs_you_count,
            results,
            cx,
        );
        let label = status.as_ref().map_or_else(
            || format!("Open slice {}", slice.name),
            |status| format!("Open slice {}, {status}", slice.name),
        );
        let weak = shell.clone();
        let focus = window
            .use_keyed_state(
                format!("project-scope-slice-focus-{}", slice.id),
                cx,
                |_, cx| cx.focus_handle().tab_stop(true),
            )
            .read(cx)
            .clone();
        let row = ListRow::new(
            format!("project-scope-slice-open-{}", slice.id),
            slice.name.clone(),
        )
        .label(label)
        .focus(&focus)
        .on_click(move |window, cx| {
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
        rows.push(match status {
            Some(status) => row.detail(status),
            None => row,
        });
    }

    let rows = row_list(rows, Some(scroll), window, cx);
    Some(super::project_home_rendering::project_home_section("Slices", rows, cx).into_any_element())
}
