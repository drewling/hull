#[allow(clippy::wildcard_imports)]
use super::super::*;
use super::{sidebar_tree_count, sidebar_tree_group_heading, sidebar_tree_status};
use gpui_component::Selectable;

pub(super) fn mission_sidebar_section(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    use crate::project_home::ProjectHomeSection;

    let mut section = div().w_full().flex().flex_col();
    match &home.mission_tree {
        ProjectHomeSection::Loading => {
            section = section.child(sidebar_tree_status("Loading missions…", theme));
        }
        ProjectHomeSection::Failed(_) => {
            section = section.child(sidebar_tree_status("Missions unavailable", theme));
        }
        ProjectHomeSection::Ready(snapshot) if !snapshot.missions.is_empty() => {
            section = section.child(sidebar_tree_group_heading("Missions", theme));
            for mission in &snapshot.missions {
                let mission_element_id = format!("sidebar-mission-focus-{}", mission.id);
                let mission_focus = window
                    .use_keyed_state(mission_element_id.clone(), cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone();
                let first_slice_focus = mission.slices.first().map(|slice| {
                    window
                        .use_keyed_state(
                            format!("sidebar-slice-focus-{}", slice.id),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone()
                });
                let mission_selected = matches!(
                    selection.destination,
                    super::AppDestination::ProjectScope(scope)
                        if scope.mission() == Some(mission.id) && scope.slice().is_none()
                );
                section = section.child(mission_sidebar_row(
                    home.project,
                    mission.id,
                    &mission.name,
                    mission.needs_you_count,
                    !mission.slices.is_empty(),
                    mission_selected,
                    &mission_focus,
                    first_slice_focus,
                    theme,
                    shell,
                ));
                for slice in &mission.slices {
                    let slice_focus = window
                        .use_keyed_state(
                            format!("sidebar-slice-focus-{}", slice.id),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone();
                    let slice_selected = matches!(
                        selection.destination,
                        super::AppDestination::ProjectScope(scope)
                            if scope.mission() == Some(mission.id)
                                && scope.slice() == Some(slice.id)
                    );
                    section = section.child(slice_sidebar_row(
                        home.project,
                        mission.id,
                        slice.id,
                        &slice.name,
                        slice.needs_you_count,
                        slice_selected,
                        &slice_focus,
                        mission_focus.clone(),
                        theme,
                        shell,
                    ));
                }
            }
        }
        ProjectHomeSection::Ready(_) => {}
    }
    section
}

#[allow(clippy::too_many_arguments)]
fn mission_sidebar_row(
    project: ProjectId,
    mission: hull_core::MissionId,
    name: &str,
    needs_you_count: u64,
    has_slices: bool,
    selected: bool,
    focus: &gpui::FocusHandle,
    first_slice_focus: Option<gpui::FocusHandle>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let scope = hull_core::Scope::new(project, Some(mission), None).ok();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
    let button_focus = (*focus).clone();
    let button = Button::new(format!("sidebar-mission-{mission}"))
        .ghost()
        .tab_stop(false)
        .selected(selected)
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .min_w_0()
        .pl(px(36.))
        .pr(px(12.))
        .justify_start()
        .text_size(px(META_SIZE))
        .text_color(theme.text)
        .accessibility_label(format!("Mission {name}"))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .when(needs_you_count > 0, |this| {
                    this.child(sidebar_tree_count(needs_you_count, theme))
                }),
        )
        .when_some(scope, |button, scope| {
            button.on_click(move |_, window, cx| {
                button_focus.focus(window, cx);
                let _ = weak.update(cx, |shell, cx| shell.open_project_scope(scope, cx));
            })
        });
    div()
        .track_focus(focus)
        .tab_stop(true)
        .w_full()
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => window.focus_prev(cx),
                "down" => window.focus_next(cx),
                "right" if has_slices => {
                    if let Some(first_slice_focus) = &first_slice_focus {
                        first_slice_focus.focus(window, cx);
                    }
                }
                "enter" | "return" => {
                    if let Ok(scope) = hull_core::Scope::new(project, Some(mission), None) {
                        let _ = weak_keyboard
                            .update(cx, |shell, cx| shell.open_project_scope(scope, cx));
                    }
                }
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
}

#[allow(clippy::too_many_arguments)]
fn slice_sidebar_row(
    project: ProjectId,
    mission: hull_core::MissionId,
    slice: hull_core::SliceId,
    name: &str,
    needs_you_count: u64,
    selected: bool,
    focus: &gpui::FocusHandle,
    parent_focus: gpui::FocusHandle,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let scope = hull_core::Scope::new(project, Some(mission), Some(slice)).ok();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
    let button_focus = (*focus).clone();
    let button = Button::new(format!("sidebar-slice-{slice}"))
        .ghost()
        .tab_stop(false)
        .selected(selected)
        .w_full()
        .h(px(SEAT_ROW_HEIGHT - 2.))
        .min_w_0()
        .pl(px(52.))
        .pr(px(12.))
        .justify_start()
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .accessibility_label(format!("Slice {name}"))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .when(needs_you_count > 0, |this| {
                    this.child(sidebar_tree_count(needs_you_count, theme))
                }),
        )
        .when_some(scope, |button, scope| {
            button.on_click(move |_, window, cx| {
                button_focus.focus(window, cx);
                let _ = weak.update(cx, |shell, cx| shell.open_project_scope(scope, cx));
            })
        });
    div()
        .track_focus(focus)
        .tab_stop(true)
        .w_full()
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => window.focus_prev(cx),
                "down" => window.focus_next(cx),
                "left" => parent_focus.focus(window, cx),
                "enter" | "return" => {
                    if let Ok(scope) = hull_core::Scope::new(project, Some(mission), Some(slice)) {
                        let _ = weak_keyboard
                            .update(cx, |shell, cx| shell.open_project_scope(scope, cx));
                    }
                }
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
}
