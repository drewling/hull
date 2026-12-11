use super::*;
use crate::theme::ActiveHullTheme as _;

#[derive(Clone)]
pub(super) struct SidebarResize;

impl Render for SidebarResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) fn clamped_sidebar_width(width: f32, window_width: f32) -> f32 {
    width.clamp(
        crate::sidebar::SIDEBAR_MIN_WIDTH,
        crate::sidebar::SIDEBAR_MAX_WIDTH.min(
            (window_width - crate::components::CHAT_PANE_MIN_WIDTH)
                .max(crate::sidebar::SIDEBAR_MIN_WIDTH),
        ),
    )
}

fn sidebar_toggle(
    shell: &AppShell,
    layout: ShellLayout,
    window: &Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let expanded = if layout.narrow {
        shell.ui.roster.sidebar_overlay
    } else {
        !layout.sidebar_collapsed
    };
    let label = if expanded {
        "Collapse sidebar"
    } else {
        "Expand sidebar"
    };
    let tooltip = sidebar_toggle_tooltip(label, cx.try_global::<KeymapState>());
    let toggle = crate::components::action_button(
        "sidebar-toggle",
        crate::components::ActionVariant::QuietIcon,
        crate::components::ActionSize::Default,
    )
    .debug_selector(|| "sidebar-toggle".to_owned())
    .icon(Icon::new(gpui_kit::assets::IconName::PanelLeft))
    .accessibility_label(tooltip.clone())
    .tooltip(tooltip)
    .on_click(cx.listener(|shell, _, window, cx| shell.toggle_sidebar_from_control(window, cx)));
    div()
        .id("sidebar-toggle-control")
        .on_key_down(
            cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    shell.toggle_sidebar_from_control(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }),
        )
        .child(crate::theme::focus_ring(
            toggle,
            &shell.sidebar_toggle_focus,
            window,
            cx,
        ))
        .into_any_element()
}

pub(super) fn sidebar_toggle_tooltip(label: &str, keymap: Option<&KeymapState>) -> String {
    keymap
        .and_then(|keymap| keymap::display_state_chord(ActionId::ToggleSidebar, keymap))
        .map_or_else(|| label.to_owned(), |chord| format!("{label} ({chord})"))
}

pub(super) fn render_titlebar(
    shell: &AppShell,
    layout: ShellLayout,
    window: &Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let toggle = sidebar_toggle(shell, layout, window, cx);
    let switcher = (layout.narrow || layout.sidebar_visible).then(|| {
        let width = if layout.narrow {
            crate::sidebar::SIDEBAR_RAIL_WIDTH
        } else {
            TITLEBAR_SWITCHER_WIDTH
        };
        shell.sidebar.update(cx, |sidebar, cx| {
            sidebar.titlebar_switcher(width, &shell.sidebar_switcher_focus, window, cx)
        })
    });
    let content = div()
        .h_full()
        .flex()
        .items_center()
        .when(cfg!(windows), |row| row.occlude())
        .pl(px(if layout.fullscreen {
            TITLEBAR_FULLSCREEN_LEADING_INSET
        } else {
            TITLEBAR_WINDOWED_LEADING_INSET
        }))
        .child(toggle)
        .when_some(switcher, |row, switcher| {
            row.child(
                div()
                    .track_focus(&shell.sidebar_switcher_focus)
                    .tab_stop(false)
                    .key_context("ProjectSwitcherTrigger")
                    .on_action({
                        let sidebar = shell.sidebar.clone();
                        move |_: &crate::sidebar::OpenSwitcher, _, cx| {
                            sidebar.update(cx, |sidebar, cx| sidebar.toggle_switcher(cx));
                        }
                    })
                    .child(switcher),
            )
        })
        .when_some(
            shell
                .active_seat_view(cx)
                .filter(|view| !view.read(cx).file_preview.read(cx).file_browser_visible())
                .map(gpui::Entity::entity_id),
            |row, seat| row.child(project_files_button(shell, seat, window, cx)),
        );
    #[cfg(windows)]
    if !layout.fullscreen {
        return gpui_component::TitleBar::new()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .pl(px(0.))
            .bg(theme.surface)
            .border_color(theme.border)
            .child(content)
            .into_any_element();
    }
    div()
        .h(px(TITLEBAR_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(content)
        .into_any_element()
}

fn project_files_button(
    shell: &AppShell,
    seat: gpui::EntityId,
    window: &Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let button = crate::components::action_button(
        ("browse-project-files", seat),
        crate::components::ActionVariant::QuietIcon,
        crate::components::ActionSize::Small,
    )
    .icon(gpui_kit::assets::IconName::Folder)
    .tab_stop(false)
    .accessibility_label("Browse project files")
    .tooltip("Browse project files")
    .on_click(cx.listener(move |shell, _, window, cx| {
        shell.open_project_files(seat, window, cx);
    }));
    crate::theme::focus_ring(button, &shell.project_files_focus, window, cx).on_key_down(
        cx.listener(move |shell, event: &gpui::KeyDownEvent, window, cx| {
            if !event.is_held
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
                && shell.open_project_files(seat, window, cx)
            {
                window.prevent_default();
                cx.stop_propagation();
            }
        }),
    )
}

impl AppShell {
    fn open_project_files(
        &mut self,
        seat: gpui::EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.active_seat_view(cx).filter(|view| {
            view.entity_id() == seat && !view.read(cx).file_preview.read(cx).file_browser_visible()
        }) else {
            return false;
        };
        self.project_files_focus.focus(window, cx);
        let preview = view.read(cx).file_preview.clone();
        preview.update(cx, |preview, cx| preview.open_project_files(window, cx));
        true
    }

    pub(super) fn resize_sidebar(
        &mut self,
        event: &gpui::DragMoveEvent<SidebarResize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let width = clamped_sidebar_width(
            f32::from(event.event.position.x),
            f32::from(window.bounds().size.width),
        );
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_width(width, cx));
    }

    pub(super) fn close_sidebar_overlay_after_resize(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT)
            || !self.ui.roster.sidebar_overlay
        {
            return;
        }
        let overlay_root_focused = self.overlay_focus_handle.is_focused(window);
        let overlay_focus_unmounted = self.ui.roster.wide_sidebar_visibility
            == WideSidebarVisibility::Hidden
            && self.overlay_focus_handle.contains_focused(window, cx);
        self.ui.roster.sidebar_overlay = false;
        if overlay_root_focused || overlay_focus_unmounted {
            self.sidebar_toggle_focus.focus(window, cx);
        }
        cx.notify();
    }
}

pub(super) fn sidebar_resize_handle(cx: &mut Context<AppShell>) -> impl IntoElement {
    gpui_component::resizable::resize_handle::<SidebarResize, SidebarResize>(
        "sidebar-resize",
        gpui::Axis::Horizontal,
    )
    .debug_selector(|| "sidebar-resize".to_owned())
    .inside(gpui_component::resizable::HandleEdge::Trailing)
    .on_drag(SidebarResize, |drag, _, _, cx| cx.new(|_| drag.clone()))
    .on_click(cx.listener(|shell, event: &gpui::ClickEvent, _, cx| {
        if event.click_count() == 2 {
            shell
                .sidebar
                .update(cx, |sidebar, cx| sidebar.set_width(SIDEBAR_WIDTH, cx));
        }
    }))
}
