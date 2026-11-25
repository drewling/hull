use super::*;
use crate::components::{page_title, section_heading};
use crate::format::truncate_seat_name;
use crate::theme::ActiveHullTheme as _;
use gpui::StatefulInteractiveElement;
use gpui_kit::TestSupportExt;
use hull_core::SeatView;

pub(super) const PROJECT_HOME_MAX_WIDTH: f32 = 880.0;
pub(super) const PROJECT_HOME_SECTION_GAP: f32 = 32.0;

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

pub(super) fn new_work_started_notice(notice: &str, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .id("new-work-notice")
        .absolute()
        .top(px(TITLEBAR_HEIGHT + spacing::MD))
        .right(px(spacing::LG))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .text_color(theme.text)
        .text_size(px(LABEL_SIZE))
        .shadow_md()
        .role(gpui::Role::Label)
        .aria_label(notice.to_owned())
        .child(notice.to_owned())
        .test_support()
}

pub(super) fn data_reset_strip(
    notice: &str,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let shell = shell.clone();
    let keyboard_shell = shell.clone();
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .child(
            div()
                .flex_1()
                .text_size(px(LABEL_SIZE))
                .child(notice.to_owned()),
        )
        .child(
            Button::new("data-reset-dismiss")
                .label("Dismiss")
                .ghost()
                .small()
                .on_key_down(move |event, _, cx| {
                    if !event.is_held
                        && event.keystroke.modifiers == gpui::Modifiers::default()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        // The window may close before the key is delivered.
                        keyboard_shell
                            .update(cx, |shell, cx| {
                                shell.data_reset_notice = None;
                                cx.notify();
                            })
                            .ok();
                        cx.stop_propagation();
                    }
                })
                .on_click(move |_, _, cx| {
                    // The window may close before the click is delivered.
                    shell
                        .update(cx, |shell, cx| {
                            shell.data_reset_notice = None;
                            cx.notify();
                        })
                        .ok();
                }),
        )
}

pub(super) fn sidebar_overlay(
    sidebar: Entity<Sidebar>,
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
        .border_color(theme.border_strong);
    let escape_shell = shell.clone();
    overlay = overlay
        .track_focus(focus_handle)
        .tab_stop(true)
        .capture_key_down(move |event, window, cx| {
            if event.keystroke.key.eq_ignore_ascii_case("escape") && !event.is_held {
                let handled = escape_shell
                    .update(cx, |shell, cx| {
                        if shell.ui.roster.sidebar_overlay {
                            shell.handle_roster_key_down(event, window, cx);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if handled {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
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
                                            Button::new("project-loading-message-lead")
                                                .label("Message lead")
                                                .small()
                                                .primary()
                                                .h(px(CONTROL_HEIGHT))
                                                .rounded(px(CONTROL_RADIUS))
                                                .on_click(move |_, window, cx| {
                                                    // The view or window may already be closed.
                                                    weak.update(cx, |shell, cx| {
                                                        shell.open_lead_chat(window, cx);
                                                    })
                                                    .ok();
                                                }),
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
                    .child(loading_section_placeholder("Active work", 3, cx)),
            ),
        )
}

pub(super) fn loading_section_placeholder(
    title: &'static str,
    row_count: usize,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let mut list = div()
        .w_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme.border)
        .rounded(px(SURFACE_RADIUS))
        .bg(theme.raised)
        .overflow_hidden();
    for index in 0..row_count {
        // Same anatomy and padding as a loaded row: dot, title and meta lines, age.
        let bar = |width: gpui::Length, height: f32| {
            div().w(width).h(px(height)).bg(theme.skeleton_fill())
        };
        list = list.child(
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
                        .bg(theme.skeleton_fill()),
                )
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
        .child(list)
}

pub(super) fn main_region(
    snapshot: &SeatRoster,
    loading_scroll_handle: &gpui::ScrollHandle,
    project_notice: Option<&str>,
    cx: &mut Context<AppShell>,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let content = if snapshot.project_name.is_none() {
        no_project_empty_state(project_notice, cx)
    } else if snapshot.availability == crate::view_model::RosterAvailability::Loading {
        div()
            .flex_1()
            .h_full()
            .child(loading_main(snapshot, loading_scroll_handle, cx))
    } else if snapshot.availability != crate::view_model::RosterAvailability::Available {
        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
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
                    .text_size(px(TITLE_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Couldn't load Hull"),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Hull couldn't read the local workspace."),
            )
            .child(div().flex().flex_row().gap(px(8.)).child(action_button(
                "Retry",
                cx.listener(|this, _, _, cx| this.request_project_load(cx)),
                cx,
            )))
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
                    Button::new(NO_PROJECT_OPEN_FOLDER_BUTTON_ID)
                        .label("Open folder")
                        .when_some(Keystroke::parse("secondary-o").ok(), |button, shortcut| {
                            button.child(Kbd::new(shortcut))
                        })
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.create_project_from_picker(cx);
                        }))
                        .on_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                if !event.is_held
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    this.create_project_from_picker(cx);
                                }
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
            Button::new("no-project-provider-settings")
                .label("Connect a provider")
                .ghost()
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
            Button::new("seat-control-unavailable")
                .label("Control")
                .small()
                .outline()
                .disabled(true)
                .accessibility_label("Control unavailable without a live seat"),
        )
}

pub(super) fn empty_state(title: &'static str, body: &'static str, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(spacing::MD))
        .child(
            div()
                .text_size(px(TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(body),
        )
}

pub(super) fn action_button(
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .id(label)
        .focusable()
        .on_click(on_click)
        .h(px(CONTROL_HEIGHT))
        .px(px(spacing::SM))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .child(label)
}

pub(super) fn project_rename_overlay(
    input: &Entity<InputState>,
    shell: gpui::WeakEntity<AppShell>,
    error: Option<&str>,
    saving: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let weak = shell.clone();
    let cancel_shell = shell;
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.overlay_scrim)
        .child(
            div()
                .w(px(PROJECT_RENAME_DIALOG_WIDTH))
                .p(px(spacing::LG))
                .flex()
                .flex_col()
                .gap(px(spacing::SM))
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .text_color(theme.text)
                .child(div().text_size(px(TITLE_SIZE)).child("Rename project"))
                .child(Input::new(input).w_full())
                .when_some(error, |dialog, message| {
                    dialog.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(message.to_owned()),
                    )
                })
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(spacing::XS))
                        .child(
                            Button::new("cancel-project-rename")
                                .label("Cancel")
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    // The view or window may already be closed.
                                    cancel_shell
                                        .update(cx, |shell, cx| {
                                            shell.rename_project = None;
                                            shell.project_notice = None;
                                            cx.notify();
                                        })
                                        .ok();
                                }),
                        )
                        .child(
                            Button::new("save-project-rename")
                                .label(if error == Some(super::PROJECT_RENAME_SAVE_ERROR) {
                                    "Retry"
                                } else {
                                    "Save"
                                })
                                .primary()
                                .when(error == Some(super::PROJECT_RENAME_SAVE_ERROR), |button| {
                                    button.w(px(PROJECT_RENAME_RETRY_WIDTH))
                                })
                                .disabled(saving)
                                .on_click(move |_, _, cx| {
                                    // The view or window may already be closed.
                                    weak.update(cx, AppShell::commit_project_rename).ok();
                                }),
                        ),
                ),
        )
}
