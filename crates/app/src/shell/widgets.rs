use super::*;
use crate::components::{page_title, section_heading};
use crate::format::truncate_seat_name;
use crate::theme::ActiveHullTheme as _;
use gpui::StatefulInteractiveElement;
use hull_core::SeatView;

gpui::actions!(hull_sidebar_overlay, [CloseOverlay]);
gpui::actions!(hull_open_folder, [OpenFolder]);

pub(crate) fn overlay_bindings() -> [gpui::KeyBinding; 1] {
    [gpui::KeyBinding::new(
        "escape",
        CloseOverlay,
        Some("SidebarOverlay"),
    )]
}

pub(crate) fn open_folder_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("enter", OpenFolder, Some("OpenFolderButton")),
        gpui::KeyBinding::new("space", OpenFolder, Some("OpenFolderButton")),
    ]
}

pub(super) const PROJECT_HOME_MAX_WIDTH: f32 = 848.0 + 2.0 * spacing::LG;
pub(super) const PROJECT_HOME_SECTION_GAP: f32 = 32.0;
const EMPTY_STATE_TITLE_SIZE: f32 = 18.0;

pub(super) fn titlebar_leading_inset(pane_start: f32, fullscreen: bool) -> f32 {
    if fullscreen {
        if pane_start > 0.0 {
            TITLEBAR_CONTENT_LEADING_INSET
        } else {
            TITLEBAR_FULLSCREEN_LEADING_INSET
        }
    } else {
        (TITLEBAR_WINDOWED_LEADING_INSET - pane_start).max(TITLEBAR_CONTENT_LEADING_INSET)
    }
}

pub(super) fn sidebar_overlay(
    sidebar: gpui::AnyElement,
    focus_handle: &FocusHandle,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let mut overlay = div()
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .h_full()
        .border_r_1()
        .border_color(theme.border)
        .shadow(vec![crate::theme::sidebar_overlay_shadow()]);
    let escape_shell = shell.clone();
    overlay = overlay
        .key_context("SidebarOverlay")
        .track_focus(focus_handle)
        .tab_stop(true)
        .on_action(move |_: &CloseOverlay, window, cx| {
            escape_shell
                .update(cx, |shell, cx| {
                    shell.ui.roster.sidebar_overlay = false;
                    shell.sidebar_toggle_focus.focus(window, cx);
                    cx.notify();
                })
                .ok();
            window.prevent_default();
        });
    overlay.child(sidebar)
}

fn loading_main(
    snapshot: &SeatRoster,
    scroll_handle: &gpui::ScrollHandle,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let weak = cx.entity().downgrade();
    let project_name = snapshot
        .project_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("Project");

    div()
        .id("project-loading-main")
        .flex_1()
        .h_full()
        .overflow_y_scroll()
        .track_scroll(scroll_handle)
        .bg(theme.bg)
        .child(
            div().w_full().flex().justify_center().child(
                div()
                    .w_full()
                    .max_w(px(PROJECT_HOME_MAX_WIDTH))
                    .px(px(spacing::LG))
                    .py(px(spacing::XL))
                    .flex()
                    .flex_col()
                    .gap(px(PROJECT_HOME_SECTION_GAP))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .gap(px(spacing::XS))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(spacing::MD))
                                    .child(page_title(project_name.to_owned()).min_w_0().truncate())
                                    .child(
                                        h_flex().items_center().gap(px(spacing::XS)).child(
                                            crate::components::action_button(
                                                "project-loading-message-lead",
                                                crate::components::ActionVariant::Primary,
                                                crate::components::ActionSize::Default,
                                            )
                                            .label("Message lead")
                                            .on_click(
                                                move |_, window, cx| {
                                                    // The view or window may already be closed.
                                                    weak.update(cx, |shell, cx| {
                                                        shell.open_lead_chat(window, cx);
                                                    })
                                                    .ok();
                                                },
                                            ),
                                        ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .pt(px(spacing::SM))
                                    .gap(px(spacing::MD))
                                    .children([96., 72., 64.].into_iter().map(|width| {
                                        div()
                                            .w(px(width))
                                            .h(px(META_SIZE))
                                            .bg(theme.skeleton_fill())
                                    })),
                            ),
                    )
                    .child(loading_active_work(cx)),
            ),
        )
}

pub(super) fn project_active_work_row_frame(
    index: usize,
    dot_color: gpui::Rgba,
    cx: &gpui::App,
) -> gpui::Div {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .when(index > 0, |row| {
            row.border_t_1().border_color(cx.hull_theme().border)
        })
        .child(
            div()
                .mt(px(spacing::XXS + spacing::XXXS))
                .size(px(spacing::XS))
                .rounded(px(SURFACE_RADIUS))
                .bg(dot_color),
        )
}

pub(super) fn loading_active_work(cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    loading_section_placeholder("Active work", 3, cx)
        .id("active-work-loading")
        .role(gpui::Role::Status)
        .aria_label("Loading active work…")
}

pub(super) fn loading_section_placeholder(
    title: &'static str,
    row_count: usize,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut list = div().w_full().flex().flex_col();
    for index in 0..row_count {
        // Same anatomy and padding as a loaded row: dot, title and meta lines, age.
        let bar = |width: gpui::Length, height: f32| {
            div().w(width).h(px(height)).bg(theme.skeleton_fill())
        };
        list = list.child(
            project_active_work_row_frame(index, theme.skeleton_fill(), cx)
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXXS))
                        .child(bar(gpui::relative(0.55).into(), BODY_SIZE))
                        .child(bar(gpui::relative(0.3).into(), META_SIZE)),
                )
                .child(bar(px(48.).into(), META_SIZE)),
        );
    }
    let heading = section_heading(
        title,
        Some(
            div()
                .w(px(16.))
                .h(px(META_SIZE))
                .bg(theme.skeleton_fill())
                .into_any_element(),
        ),
        cx,
    );
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(heading)
        .child(super::project_home_rendering::project_home_raised_group(
            list, cx,
        ))
}

pub(super) fn main_region(
    snapshot: &SeatRoster,
    loading_scroll_handle: &gpui::ScrollHandle,
    project_notice: Option<&str>,
    retry_context: (Option<hull_core::ProjectId>, &gpui::FocusHandle),
    cx: &mut Context<AppShell>,
) -> gpui::Div {
    let (project, retry_focus) = retry_context;
    let retry_focus = retry_focus.clone();
    let theme = cx.hull_theme();
    let content = if snapshot.project_name.is_none() {
        no_project_empty_state(project_notice, cx)
    } else if snapshot.availability == crate::view_model::RosterAvailability::Loading {
        div()
            .flex_1()
            .h_full()
            .child(loading_main(snapshot, loading_scroll_handle, cx))
    } else if snapshot.availability != crate::view_model::RosterAvailability::Available {
        centered_shell_state()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(TITLE_SIZE))
                    .text_color(theme.status_error)
                    .child(
                        Icon::new(IconName::CircleX)
                            .size(px(TITLE_SIZE))
                            .text_color(theme.status_error),
                    ),
            )
            .child(
                div()
                    .id("workspace-roster-unavailable")
                    .role(gpui::Role::Status)
                    .aria_label("Couldn’t load Hull. Hull couldn’t read the local workspace.")
                    .text_size(px(EMPTY_STATE_TITLE_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Couldn’t load Hull"),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Hull couldn’t read the local workspace."),
            )
            .child(
                div().track_focus(&retry_focus).tab_stop(false).child(
                    crate::components::action_button(
                        "Retry",
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Default,
                    )
                    .label("Retry")
                    .on_click(cx.listener(move |this, event, window, cx| {
                        if this.runtime_data.as_ref().map(|data| data.project()) == project
                            && this.snapshot.project_name.is_some()
                            && this.snapshot.availability
                                == crate::view_model::RosterAvailability::Unavailable
                            && !this.load_in_flight
                        {
                            if matches!(event, gpui::ClickEvent::Keyboard(_))
                                && retry_focus.contains_focused(window, cx)
                            {
                                this.sidebar_toggle_focus.focus(window, cx);
                            }
                            this.request_project_load(cx);
                        }
                    })),
                ),
            )
    } else if snapshot.seats.is_empty() {
        empty_state(
            "No seats yet",
            "Seats appear here after they join this project.",
            cx,
        )
    } else {
        empty_state(
            "Select a seat",
            "Choose a seat from the sidebar to view its activity.",
            cx,
        )
    };
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.bg)
        .child(content)
}

pub(super) const NO_PROJECT_OPEN_FOLDER_BUTTON_ID: &str = "no-project-open-folder";
pub(super) const NO_PROJECT_OPEN_FOLDER_SCOPE_ID: &str = "no-project-open-folder-scope";

pub(super) fn no_project_empty_state(
    project_notice: Option<&str>,
    cx: &mut Context<AppShell>,
) -> gpui::Div {
    let theme = cx.hull_theme();
    empty_state("No project open", "Choose a folder to add a project.", cx)
        .child(
            div()
                .id(NO_PROJECT_OPEN_FOLDER_SCOPE_ID)
                .flex()
                .justify_center()
                .child(
                    crate::components::action_button(
                        NO_PROJECT_OPEN_FOLDER_BUTTON_ID,
                        crate::components::ActionVariant::Primary,
                        crate::components::ActionSize::Default,
                    )
                    .key_context("OpenFolderButton")
                    .label("Open folder")
                    .when_some(Keystroke::parse("secondary-o").ok(), |button, shortcut| {
                        button.child(Kbd::new(shortcut))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.create_project_from_picker(cx);
                    }))
                    .on_action(cx.listener(
                        |this, _: &OpenFolder, window, cx| {
                            window.prevent_default();
                            this.create_project_from_picker(cx);
                        },
                    )),
                ),
        )
        .when_some(project_notice, |state, notice| {
            state.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(notice.to_owned()),
            )
        })
        .child({
            let settings = cx.entity().downgrade();
            crate::components::action_button(
                "no-project-provider-settings",
                crate::components::ActionVariant::Quiet,
                crate::components::ActionSize::Default,
            )
            .label("Connect a provider")
            .text_color(theme.accent)
            .on_click(move |_, window, cx| {
                // The view or window may already be closed.
                settings
                    .update(cx, |shell, cx| {
                        shell.open_settings(window, cx);
                    })
                    .ok();
            })
        })
}

pub(super) fn detail_header(
    seat: &SeatView,
    pod: Option<String>,
    layout: DetailLayout,
    fullscreen: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let pod = pod.unwrap_or_else(|| "Ungrouped".to_owned());
    let name = truncate_seat_name(&seat.display_name, layout.name_limit);
    let pane_start = if layout.rail_mode {
        SIDEBAR_RAIL_WIDTH
    } else if layout.sidebar_visible {
        SIDEBAR_WIDTH
    } else {
        0.0
    };
    div()
        .flex_1()
        .h(px(TITLEBAR_HEIGHT))
        .pl(px(titlebar_leading_inset(pane_start, fullscreen)))
        .pr(px(16.))
        .pt(px(TITLEBAR_TOP_PAD))
        .flex()
        .items_center()
        .gap(px(12.))
        .bg(theme.bg)
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(TITLE_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("· {pod}")),
                ),
        )
        // This fallback header appears without a live Runtime seat view, so a
        // persisted status such as Running is not evidence of current activity.
        .child(
            div()
                .h(px(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(CONTROL_RADIUS))
                .bg(theme.surface)
                .text_size(px(META_SIZE))
                .text_color(theme.status_mark_color(AppSeatStatus::Unknown, true))
                .flex_shrink_0()
                .child("Unavailable"),
        )
        .child(
            crate::components::action_button(
                "seat-control-unavailable",
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Small,
            )
            .label("Control")
            .disabled(true)
            .accessibility_label("Control unavailable without a live seat"),
        )
}

fn centered_shell_state() -> gpui::Div {
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
}

pub(super) fn empty_state(title: &'static str, body: &'static str, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    centered_shell_state()
        .gap(px(spacing::MD))
        .child(
            div()
                .max_w_full()
                .text_center()
                .text_size(px(EMPTY_STATE_TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .max_w_full()
                .text_center()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(body),
        )
}
