use super::*;
use crate::components::empty_state_note;
use crate::theme::ActiveHullTheme as _;

const PROJECT_SCOPE_SLICE_ROW_HEIGHT: f32 = 36.0;

pub(super) fn project_scope_slices(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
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
    let mut rows = div().w_full().flex().flex_col().gap(px(spacing::XXS));

    if mission.slices.is_empty() {
        rows = rows.child(empty_state_note("No slices in this mission.", cx));
    } else {
        for slice in &mission.slices {
            let Ok(slice_scope) =
                hull_core::Scope::new(scope.project(), Some(mission_id), Some(slice.id))
            else {
                continue;
            };
            let waiting = slice.needs_you_count;
            let accessible_label = if waiting == 0 {
                format!("Open slice {}", slice.name)
            } else {
                format!("Open slice {}, {waiting} waiting on you", slice.name)
            };
            let weak = shell.clone();
            let button = Button::new(format!("project-scope-slice-open-{}", slice.id))
                .text()
                .w_full()
                .h_full()
                .px(px(0.))
                .justify_start()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text)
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
                                .truncate()
                                .child(slice.name.clone()),
                        )
                        .when(waiting > 0, |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
                                    .child(format!("{waiting} waiting on you")),
                            )
                        })
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(px(crate::theme::INLINE_ICON_SIZE)),
                        ),
                )
                .on_click(move |_, _, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, |shell, cx| {
                        shell.open_project_scope(slice_scope, cx);
                    })
                    .ok();
                });
            let row = h_flex()
                .id(format!("project-scope-slice-row-{}", slice.id))
                .w_full()
                .h(px(PROJECT_SCOPE_SLICE_ROW_HEIGHT))
                .items_center()
                .child(button);
            rows = rows.child(theme.list_row(row, false));
        }
    }

    Some(super::project_home_rendering::project_home_section("Slices", rows, cx).into_any_element())
}
