use super::*;
use crate::theme::{ActiveHullTheme as _, spacing};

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
        crate::components::ActionVariant::Quiet,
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
                if crate::components::is_plain_activation(event) {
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

/// Where the strip's controls end, measured from the main pane's left edge.
pub(super) fn controls_over_content(shell: &AppShell, layout: ShellLayout, cx: &gpui::App) -> f32 {
    if !layout.narrow && layout.sidebar_visible && !layout.sidebar_collapsed {
        return 0.;
    }
    let leading = if layout.fullscreen {
        TITLEBAR_FULLSCREEN_LEADING_INSET
    } else {
        TITLEBAR_WINDOWED_LEADING_INSET
    };
    let switcher = if layout.narrow {
        crate::sidebar::SIDEBAR_RAIL_WIDTH + spacing::XS
    } else if layout.sidebar_visible {
        TITLEBAR_SWITCHER_WIDTH + spacing::XS
    } else {
        0.
    };
    let rail = if layout.narrow || layout.sidebar_visible {
        crate::sidebar::SIDEBAR_RAIL_WIDTH.min(shell.sidebar.read(cx).width())
    } else {
        0.
    };
    leading + crate::theme::CONTROL_HEIGHT + switcher - rail
}

/// The top strip. Beside an expanded sidebar its left part is that sidebar's surface, so the
/// sidebar runs the full height with the window controls and project switcher inside it.
pub(super) fn render_titlebar(
    shell: &AppShell,
    layout: ShellLayout,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let progress = if layout.narrow {
        0.
    } else {
        crate::interaction_motion::panel_progress(
            "titlebar-sidebar",
            !layout.sidebar_collapsed,
            window,
            cx,
        )
    };
    let theme = cx.hull_theme();
    let toggle = sidebar_toggle(shell, layout, window, cx);
    let leading = if layout.fullscreen {
        TITLEBAR_FULLSCREEN_LEADING_INSET
    } else {
        TITLEBAR_WINDOWED_LEADING_INSET
    };
    let sidebar_width = shell.sidebar.read(cx).width();
    let switcher = (layout.narrow || layout.sidebar_visible).then(|| {
        let width = if layout.narrow {
            crate::sidebar::SIDEBAR_RAIL_WIDTH
        } else {
            // Expanded, it fills what the sidebar has left after the toggle.
            let inside = sidebar_width - leading - crate::theme::CONTROL_HEIGHT - spacing::XS;
            TITLEBAR_SWITCHER_WIDTH + (inside - TITLEBAR_SWITCHER_WIDTH) * progress
        };
        shell.sidebar.update(cx, |sidebar, cx| {
            sidebar.titlebar_switcher(width, &shell.sidebar_switcher_focus, window, cx)
        })
    });
    let surface_width = sidebar_width * progress;
    div()
        .relative()
        .h(px(TITLEBAR_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .flex_shrink_0()
        .pl(px(leading))
        // The main pane paints its own top; this covers what an icon rail leaves beside it.
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(surface_width))
                .w(px(crate::sidebar::SIDEBAR_RAIL_WIDTH * (1. - progress)))
                .bg(theme.bg),
        )
        .when(progress > 0., |row| {
            row.child(
                div()
                    .debug_selector(|| "titlebar-sidebar".to_owned())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(surface_width))
                    .bg(crate::sidebar::sidebar_surface(false, cx))
                    .border_r_1()
                    .border_color(theme.border),
            )
        })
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
        .into_any_element()
}

impl AppShell {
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

    /// A key press on the focused divider, held to the same limits as a drag.
    fn resize_sidebar_by(&mut self, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        let width = clamped_sidebar_width(
            self.sidebar.read(cx).width() + delta,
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

pub(super) fn sidebar_resize_handle(
    focus: &gpui::FocusHandle,
    window: &Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let hit = crate::theme::FILE_DIVIDER_HIT_WIDTH;
    let press_focus = focus.clone();
    crate::components::resize_divider::<SidebarResize, _>(
        "sidebar-resize",
        "Resize sidebar",
        gpui::Axis::Horizontal,
        focus,
        window,
        cx,
        |handle| {
            handle
                .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                    press_focus.focus(window, cx)
                })
                .on_drag(SidebarResize, |drag, _, _, cx| cx.new(|_| drag.clone()))
                .on_click(cx.listener(|shell, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() == 2 {
                        shell
                            .sidebar
                            .update(cx, |sidebar, cx| sidebar.set_width(SIDEBAR_WIDTH, cx));
                    }
                }))
        },
    )
    .key_context("SidebarDivider")
    .absolute()
    .top_0()
    .right(px(-hit / 2.))
    .on_action(
        cx.listener(|shell, _: &crate::components::ResizeLeft, window, cx| {
            shell.resize_sidebar_by(-crate::theme::spacing::SM, window, cx);
        }),
    )
    .on_action(
        cx.listener(|shell, _: &crate::components::ResizeRight, window, cx| {
            shell.resize_sidebar_by(crate::theme::spacing::SM, window, cx);
        }),
    )
}
