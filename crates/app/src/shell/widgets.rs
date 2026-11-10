use super::sidebar_rendering::project_list_rows;
use super::*;
use crate::components::{empty_state_note, page_title, section_heading};
use crate::theme::ActiveHullTheme as _;
use gpui::StatefulInteractiveElement;

mod sidebar;
pub(super) use sidebar::*;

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
        .absolute()
        .bottom(px(20.0))
        .right(px(20.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .text_color(theme.text)
        .text_size(px(LABEL_SIZE))
        .shadow_md()
        .child(notice.to_owned())
}

#[allow(
    clippy::too_many_arguments,
    reason = "Passes the complete existing sidebar state once into the overlay composition."
)]
pub(super) fn sidebar_overlay(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    snapshot: &AppSnapshot,
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<hull_core::ProjectId>,
    project_home: Option<&crate::project_home::ProjectHomeModel>,
    project_list_loading: bool,
    project_list_error: bool,
    project_list_next_offset: Option<usize>,
    project_command_busy: bool,
    project_menu: Option<ProjectId>,
    project_notice: Option<&str>,
    inbox_count: crate::decisions::InboxCountState,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    switcher: AnyElement,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let focused_handle = selection
        .overlay_focus
        .as_ref()
        .map(|(_, focus_handle)| focus_handle.clone());
    let overlay_selection = SidebarSelection {
        rail_index: selection.rail_index,
        keyboard_navigation_active: selection.keyboard_navigation_active,
        selected_index: selection.selected_index,
        overlay_focus: None,
        destination: selection.destination,
        hull_conversation_unread: selection.hull_conversation_unread,
        away: selection.away,
    };
    let sidebar = sidebar(
        window,
        cx,
        SIDEBAR_WIDTH,
        false,
        snapshot,
        projects,
        selected_project,
        project_home,
        project_list_loading,
        project_list_error,
        project_list_next_offset,
        project_command_busy,
        project_menu,
        project_notice,
        inbox_count,
        &overlay_selection,
        shell.clone(),
        switcher,
    );
    let mut overlay = div()
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .h_full()
        .border_r_1()
        .border_color(theme.border_strong);
    if let Some(focus_handle) = focused_handle {
        let escape_shell = shell.clone();
        overlay = overlay
            .track_focus(&focus_handle)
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
    }
    overlay.child(sidebar)
}

pub(super) fn palette_footer(palette: &PaletteState, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let enter_action = palette.selected_result().map(|result| {
        let status = if matches!(&result.id, PaletteResultId::PromptCommandDiagnostics) {
            if palette.diagnostics_expanded() {
                "Hide"
            } else {
                "Details"
            }
        } else {
            match &result.availability {
                Availability::Unavailable(_) => "Unavailable",
                Availability::Available => match &result.id {
                    PaletteResultId::Seat(_)
                    | PaletteResultId::Command(PaletteCommandId::OpenProject) => "Open",
                    PaletteResultId::PromptCommand(_) => "Use",
                    PaletteResultId::PromptCommandRetry => "Retry",
                    PaletteResultId::PromptCommandEmpty
                    | PaletteResultId::PromptCommandDiagnostics => "Unavailable",
                    PaletteResultId::Command(_) => "Run",
                },
            }
        };
        h_flex()
            .items_center()
            .gap(px(spacing::XS))
            .child(Kbd::new(
                Keystroke::parse("enter").expect("valid enter key"),
            ))
            .child(status)
    });
    let result_count = palette.result_count();
    let count_label = if result_count == 1 {
        "1 result".to_owned()
    } else {
        format!("{result_count} results")
    };
    div()
        .h(px(32.0))
        .flex_shrink_0()
        .w_full()
        .px(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(theme.border)
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_faint)
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .child(Kbd::new(Keystroke::parse("up").expect("valid up key")))
                .child(Kbd::new(Keystroke::parse("down").expect("valid down key")))
                .child("Navigate")
                .children(enter_action)
                .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
                .child("Close"),
        )
        .child(count_label)
}

pub(super) fn palette_notice(notice: &str, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex_shrink_0()
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .border_t_1()
        .border_color(theme.border)
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_faint)
        .whitespace_normal()
        .child(notice.to_owned())
}

pub(super) fn swallow_held_palette_enter(
    is_held: bool,
    palette_open: bool,
    latched: &mut bool,
) -> bool {
    if is_held {
        *latched
    } else {
        *latched = palette_open;
        false
    }
}

pub(super) fn consume_palette_enter_key_up(is_enter: bool, latched: &mut bool) -> bool {
    if is_enter && *latched {
        *latched = false;
        true
    } else {
        false
    }
}

fn loading_main(
    snapshot: &AppSnapshot,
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
                                            Button::new("project-loading-new-work")
                                                .label("New work")
                                                .small()
                                                .primary()
                                                .h(px(CONTROL_HEIGHT))
                                                .rounded(px(CONTROL_RADIUS))
                                                .on_click(move |_, window, cx| {
                                                    let _ = weak.update(cx, |shell, cx| {
                                                        shell.open_new_work(window, cx);
                                                    });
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
                    .child(loading_section_placeholder("Active work", 3, None, cx))
                    .child(loading_section_placeholder(
                        "Needs you",
                        2,
                        Some(PROJECT_HOME_DECISION_ROW_HEIGHT),
                        cx,
                    )),
            ),
        )
}

pub(super) fn loading_section_placeholder(
    title: &'static str,
    row_count: usize,
    fixed_row_height: Option<f32>,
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
                .when_some(fixed_row_height, |row, height| {
                    row.h(px(height)).items_center()
                })
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .child(
                    div()
                        .when(fixed_row_height.is_none(), |dot| {
                            dot.mt(px(spacing::XXS + spacing::XXXS))
                        })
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
    snapshot: &AppSnapshot,
    loading_scroll_handle: &gpui::ScrollHandle,
    project_notice: Option<&str>,
    cx: &mut Context<AppShell>,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let content = match snapshot.screen {
        AppScreen::NoProject => no_project_empty_state(project_notice, cx),
        AppScreen::Loading => {
            div()
                .flex_1()
                .h_full()
                .child(loading_main(snapshot, loading_scroll_handle, cx))
        }
        AppScreen::LoadError => div()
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
            ))),
        AppScreen::NoSeats => empty_state(
            "No seats yet",
            "Seats appear here after they join this project.",
            cx,
        ),
        AppScreen::Populated => empty_state(
            "Select a seat",
            "Choose a seat from the sidebar to view its activity.",
            cx,
        ),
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
                .label("Sign in to a provider")
                .ghost()
                .text_color(theme.accent)
                .on_click(move |_, window, cx| {
                    let _ = settings.update(cx, |shell, cx| {
                        shell.open_settings_from_interaction(window, cx);
                    });
                })
        })
}

pub(super) fn detail_header(
    seat: &AppSeat,
    layout: DetailLayout,
    fullscreen: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let pod = seat.pod.as_deref().unwrap_or("Ungrouped");
    let name = truncate_seat_name(&seat.name, layout.name_limit);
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

pub(super) fn status_dot(status: AppSeatStatus, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme.status_mark_color(status, theme.increase_contrast))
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
