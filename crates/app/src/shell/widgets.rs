use super::sidebar_rendering::project_list_rows;
use super::*;
use crate::components::{empty_state_note, page_title, section_heading};
use gpui::StatefulInteractiveElement;

pub(super) fn disconnected_banner_visible(snapshot: &AppSnapshot) -> bool {
    matches!(snapshot.screen, AppScreen::Disconnected)
}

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

pub(super) fn new_work_started_notice(notice: &str, theme: &Theme) -> impl IntoElement {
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
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    switcher: AnyElement,
) -> impl IntoElement {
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
        theme,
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

pub(super) fn fixture_appearance(system_appearance: WindowAppearance) -> WindowAppearance {
    crate::theme::effective_appearance(system_appearance)
}

pub(super) fn palette_footer(palette: &PaletteState, theme: &Theme) -> impl IntoElement {
    let footer_status = match palette.selected_result() {
        Some(result) => match &result.availability {
            Availability::Unavailable(_) => "Unavailable".to_owned(),
            Availability::Available => match &result.id {
                PaletteResultId::Seat(_) => "Open".to_owned(),
                PaletteResultId::PromptCommand(_) => "Use".to_owned(),
                PaletteResultId::PromptCommandRetry => "Retry".to_owned(),
                PaletteResultId::PromptCommandEmpty | PaletteResultId::PromptCommandDiagnostics => {
                    "Unavailable".to_owned()
                }
                PaletteResultId::Command(PaletteCommandId::ClearSearch) => "Clear".to_owned(),
                PaletteResultId::Command(_) => "Run".to_owned(),
            },
        },
        None => "Run".to_owned(),
    };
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
                .child(Kbd::new(
                    Keystroke::parse("enter").expect("valid enter key"),
                ))
                .child(footer_status)
                .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
                .child("Close"),
        )
        .child(count_label)
}

pub(super) fn palette_notice(notice: &str, theme: &Theme) -> impl IntoElement {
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

#[allow(
    clippy::fn_params_excessive_bools,
    reason = "The independent loading, error, and busy flags represent separate sidebar states."
)]
#[allow(
    clippy::too_many_arguments,
    reason = "The sidebar composes its existing state and callbacks without rebuilding a parallel context object."
)]
#[allow(
    clippy::too_many_lines,
    reason = "Keeps ordered sidebar sections and their destination-specific visibility together."
)]
pub(super) fn sidebar(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    width: f32,
    narrow: bool,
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
    theme: &Theme,
    selection: &SidebarSelection,
    shell: gpui::WeakEntity<AppShell>,
    switcher: AnyElement,
) -> impl IntoElement {
    let mut sidebar = div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border);

    let conversation_row = super::hull_conversation_sidebar::row(
        window,
        cx,
        narrow,
        theme,
        selection.destination == AppDestination::HullConversation,
        selection.hull_conversation_unread,
        &shell,
    );
    if narrow {
        let project_home = selected_project
            .and_then(|project| project_home.filter(|home| home.project == project));
        let status_unconfirmed = project_home
            .is_some_and(|home| home.folder_issue.is_some() || home.recovery_issue.is_some());
        let unconfirmed_seat_ids = project_home
            .and_then(|home| match &home.seats {
                crate::project_home::ProjectHomeSection::Ready(seats) => Some(
                    seats
                        .iter()
                        .filter(|seat| {
                            matches!(
                                seat.view.current_run,
                                hull_core::ViewAvailability::Available(Some(_))
                            ) && seat.view.delivery.execution != hull_core::ExecutionState::Active
                        })
                        .map(|seat| seat.view.seat.to_string())
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        return narrow_sidebar(
            snapshot,
            status_unconfirmed,
            &unconfirmed_seat_ids,
            selected_project.is_some(),
            theme,
            selection,
            shell,
            (switcher, conversation_row),
        );
    }

    sidebar = sidebar.child(switcher).child(conversation_row);

    if snapshot.screen == AppScreen::Loading {
        sidebar = sidebar
            .child(inbox_row(
                theme,
                selection.destination == AppDestination::Inbox,
                inbox_count,
            ))
            .child(project_list_rows(
                window,
                cx,
                projects,
                selected_project,
                project_list_loading
                    || (snapshot.screen == AppScreen::Loading && !project_list_error),
                project_list_error,
                project_list_next_offset,
                project_command_busy,
                project_menu,
                project_notice,
                theme,
                &shell,
                &[],
                project_home,
                width,
                selection,
            ));
    } else if snapshot.screen == AppScreen::NoSeats {
        sidebar = sidebar
            .child(inbox_row(
                theme,
                selection.destination == AppDestination::Inbox,
                inbox_count,
            ))
            .child(project_list_rows(
                window,
                cx,
                projects,
                selected_project,
                project_list_loading,
                project_list_error,
                project_list_next_offset,
                project_command_busy,
                project_menu,
                project_notice,
                theme,
                &shell,
                &[],
                project_home,
                width,
                selection,
            ))
            .child(
                div()
                    .px(px(16.))
                    .child(empty_state_note("No seats yet", theme)),
            );
    } else {
        let theme = *theme;
        sidebar = sidebar
            .child(inbox_row(
                &theme,
                selection.destination == AppDestination::Inbox,
                inbox_count,
            ))
            .child(project_list_rows(
                window,
                cx,
                projects,
                selected_project,
                project_list_loading,
                project_list_error,
                project_list_next_offset,
                project_command_busy,
                project_menu,
                project_notice,
                &theme,
                &shell,
                &snapshot.seats,
                project_home,
                width,
                selection,
            ));
    }
    sidebar = sidebar
        .child(super::sidebar_rendering::project_navigation_rows(
            theme,
            &shell,
            selection,
            selected_project.is_some(),
        ))
        .child(div().flex_1())
        .child(away_sidebar_row(
            theme,
            selection.away.status,
            crate::away_footer::AwayFooterLayout::Full,
            selection.away.busy,
            selection.away.briefing,
            shell.clone(),
        ))
        .child(settings_sidebar_row(
            theme,
            selection.destination == AppDestination::Settings,
            shell.clone(),
        ));
    sidebar
}

fn away_sidebar_row(
    theme: &Theme,
    status: crate::away_footer::AwayFooterStatus,
    layout: crate::away_footer::AwayFooterLayout,
    busy: bool,
    briefing: crate::away_footer::AwayBriefingState,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let toggle_shell = shell.clone();
    crate::away_footer::render(
        theme,
        status,
        layout,
        busy,
        briefing,
        move |checked, window, cx| {
            let _ = toggle_shell.update(cx, |shell, cx| {
                shell.request_away_mode(*checked, window, cx);
            });
        },
        move |window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.open_away_briefing(window, cx));
        },
    )
}

pub(super) fn settings_sidebar_row(
    theme: &Theme,
    active: bool,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    HullRow::new("sidebar-settings", theme)
        .selected(active)
        .h(px(36.))
        .w_full()
        .items_center()
        .px(px(crate::sidebar::ROW_PAD_X))
        .text_size(px(BODY_SIZE))
        .accessibility_label("Settings and shortcuts")
        .on_click(move |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        })
        .child(
            h_flex()
                .h(px(28.))
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex()
                        .justify_center()
                        .child(settings_sidebar_icon(
                            theme,
                            crate::theme::SIDEBAR_NAV_ICON_SIZE,
                        )),
                )
                .child("Settings"),
        )
}

pub(super) fn sidebar_seat_roster(
    seats: &[(usize, AppSeat)],
    sidebar_width: f32,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let entries = seats
        .iter()
        .map(|(fixture_index, seat)| SidebarEntry::Seat {
            fixture_index: *fixture_index,
            seat: seat.clone(),
        })
        .collect::<Vec<_>>();
    let theme = *theme;
    let selection = SidebarSelection {
        rail_index: selection.rail_index,
        keyboard_navigation_active: selection.keyboard_navigation_active,
        selected_index: selection.selected_index,
        hull_conversation_unread: selection.hull_conversation_unread,
        away: selection.away,
        overlay_focus: selection.overlay_focus.clone(),
        destination: selection.destination,
    };
    let weak_shell = shell.clone();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(entries.iter().map(move |entry| match entry {
            SidebarEntry::Seat {
                fixture_index,
                seat,
            } => {
                let seat_index = *fixture_index;
                let weak_shell = weak_shell.clone();
                let focus_handle = selection
                    .overlay_focus
                    .as_ref()
                    .filter(|(focused_index, _)| *focused_index == seat_index)
                    .map(|(_, handle)| handle);
                seat_row(
                    seat_index,
                    seat.clone(),
                    sidebar_width,
                    &theme,
                    RowState {
                        selected: !selection.destination.is_inbox()
                            && selection.selected_index == Some(seat_index),
                        keyboard_focused: keyboard_row_is_focused(
                            selection.keyboard_navigation_active,
                            selection.rail_index,
                            seat_index,
                        ),
                    },
                    focus_handle,
                    move |_, _, cx| {
                        let _ = weak_shell.update(cx, |shell, cx| {
                            shell.selected_index = Some(seat_index);
                            shell.started_seat_to_select = None;
                            shell.rail_index = seat_index;
                            shell.set_destination(AppDestination::Seats, cx);
                            cx.notify();
                        });
                    },
                )
                .into_any_element()
            }
        }))
}

pub(super) fn projects_status(text: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(crate::theme::SIDEBAR_HEADER_INSET_X))
        .py(px(8.))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(text.to_owned())
}

pub(super) fn project_rename_overlay(
    input: &Entity<InputState>,
    theme: &Theme,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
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
                .w(px(DIALOG_WIDTH))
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
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            Button::new("cancel-project-rename")
                                .label("Cancel")
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    let _ = cancel_shell.update(cx, |shell, cx| {
                                        shell.rename_project = None;
                                        shell.project_notice = None;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            Button::new("save-project-rename")
                                .label("Save")
                                .primary()
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, AppShell::commit_project_rename);
                                }),
                        ),
                ),
        )
}

/// Fixed Inbox entry above the seat list. Dispatches the same action as the
/// palette so every path into the Inbox shares one handler.
pub(super) fn inbox_row(
    theme: &Theme,
    active: bool,
    count: crate::decisions::InboxCountState,
) -> impl IntoElement {
    let muted = theme.text_muted;
    let trailing = if inbox_count_is_unknown(count) {
        div()
            .text_size(px(META_SIZE))
            .text_color(theme.status_waiting)
            .child("Unknown")
            .into_any_element()
    } else {
        match visible_inbox_count(count) {
            Some(count) => div()
                .text_size(px(META_SIZE))
                .text_color(muted)
                .child(count.to_string())
                .into_any_element(),
            None => div().into_any_element(),
        }
    };
    HullRow::new("sidebar-inbox", theme)
        .selected(active)
        .h(px(crate::theme::SIDEBAR_NAV_ROW_HEIGHT))
        .w_full()
        .items_center()
        .px(px(crate::sidebar::ROW_PAD_X))
        .py_0()
        .text_size(px(BODY_SIZE))
        .accessibility_label(if inbox_count_is_unknown(count) {
            "Inbox, count unknown"
        } else {
            "Inbox"
        })
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
        })
        .child(
            h_flex()
                .h(px(crate::theme::SIDEBAR_NAV_ROW_HEIGHT))
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Inbox)
                                .size(px(crate::theme::SIDEBAR_NAV_ICON_SIZE))
                                .text_color(muted),
                        ),
                )
                .child("Inbox")
                .child(div().flex_1())
                .child(trailing),
        )
}

pub(super) fn visible_inbox_count(count: crate::decisions::InboxCountState) -> Option<usize> {
    match count {
        crate::decisions::InboxCountState::Ready(count) if count > 0 => Some(count),
        crate::decisions::InboxCountState::Loading
        | crate::decisions::InboxCountState::Ready(_)
        | crate::decisions::InboxCountState::Failed => None,
    }
}

pub(super) fn inbox_count_is_unknown(count: crate::decisions::InboxCountState) -> bool {
    count == crate::decisions::InboxCountState::Failed
}

#[allow(
    clippy::too_many_arguments,
    reason = "Keeps compact sidebar state, project availability, callbacks, and row elements explicit without a one-use context wrapper."
)]
pub(super) fn narrow_sidebar(
    snapshot: &AppSnapshot,
    status_unconfirmed: bool,
    unconfirmed_seat_ids: &[String],
    learned_available: bool,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: gpui::WeakEntity<AppShell>,
    (switcher, conversation_row): (AnyElement, AnyElement),
) -> gpui::Div {
    let SidebarSelection {
        rail_index,
        keyboard_navigation_active,
        selected_index,
        destination,
        ..
    } = *selection;
    let theme = *theme;
    let statuses = snapshot
        .seats
        .iter()
        .map(|seat| {
            (
                if status_unconfirmed || unconfirmed_seat_ids.iter().any(|id| id == &seat.id) {
                    AppSeatStatus::Unknown
                } else {
                    seat.status
                },
                seat.name.clone(),
            )
        })
        .collect::<Vec<_>>();
    let settings_shell = shell.clone();
    let rail_shell = shell.clone();
    div()
        .w(px(SIDEBAR_RAIL_WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .child(switcher)
        .child(conversation_row)
        .child(rail_inbox_button(
            &theme,
            destination == AppDestination::Inbox,
        ))
        .child(rail_destination_button(
            &theme,
            destination == AppDestination::Routines,
            IconName::Calendar,
            "Routines",
            shell.clone(),
            AppDestination::Routines,
            None,
        ))
        .child(rail_destination_button(
            &theme,
            learned_available && destination == AppDestination::UserModel,
            IconName::CircleUser,
            "What Hull has learned",
            shell.clone(),
            AppDestination::UserModel,
            (!learned_available).then_some("Select a project to view what Hull has learned"),
        ))
        .child(narrow_rail_seat_list(
            statuses,
            destination,
            selected_index,
            keyboard_navigation_active,
            rail_index,
            rail_shell,
            &theme,
        ))
        .child(away_sidebar_row(
            &theme,
            selection.away.status,
            crate::away_footer::AwayFooterLayout::Compact,
            selection.away.busy,
            selection.away.briefing,
            shell,
        ))
        .child(centered_rail_item(
            HullRow::new("rail-settings", &theme)
                .selected(destination == AppDestination::Settings)
                .focusable()
                .size(px(crate::sidebar::RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .accessibility_label("Settings and shortcuts")
                .tooltip("Settings and shortcuts")
                .child(settings_sidebar_icon(&theme, crate::theme::ICON_SIZE))
                .on_click(move |_, window, cx| {
                    let _ = settings_shell.update(cx, |shell, cx| shell.open_settings(window, cx));
                }),
        ))
}

fn centered_rail_item(child: impl IntoElement) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .child(child)
        .into_any_element()
}

fn narrow_rail_seat_list(
    statuses: Vec<(AppSeatStatus, String)>,
    destination: AppDestination,
    selected_index: Option<usize>,
    keyboard_navigation_active: bool,
    rail_index: usize,
    shell: gpui::WeakEntity<AppShell>,
    theme: &Theme,
) -> impl IntoElement {
    let theme = *theme;
    uniform_list("seat-rail", statuses.len(), move |range, _window, _cx| {
        range
            .map(|index| {
                let (status, name) = statuses[index].clone();
                let selected = !destination.is_inbox() && selected_index == Some(index);
                let rail_focus = keyboard_row_is_focused(
                    keyboard_navigation_active && destination == AppDestination::Seats,
                    rail_index,
                    index,
                );
                centered_rail_item(rail_seat_row(
                    index,
                    status,
                    &name,
                    selected,
                    rail_focus,
                    shell.clone(),
                    &theme,
                ))
            })
            .collect::<Vec<_>>()
    })
    .flex_1()
    .w_full()
}

fn settings_sidebar_icon(theme: &Theme, size: f32) -> impl IntoElement {
    Icon::new(IconName::Settings)
        .size(px(size))
        .text_color(theme.text_muted)
}

pub(super) fn rail_seat_row(
    index: usize,
    status: AppSeatStatus,
    name: &str,
    selected: bool,
    keyboard_focused: bool,
    shell: gpui::WeakEntity<AppShell>,
    theme: &Theme,
) -> impl IntoElement + 'static {
    let theme = *theme;
    let initial = name
        .chars()
        .find(|character| character.is_alphanumeric())
        .map_or_else(
            || "?".to_owned(),
            |character| character.to_uppercase().collect::<String>(),
        );
    let seat_label = format!("{name}, {} status", status.label().to_lowercase());
    HullRow::new(("seat-rail", index), &theme)
        .selected(selected || keyboard_focused)
        .focusable()
        .size(px(crate::sidebar::RAIL_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .accessibility_label(seat_label.clone())
        .tooltip(name.to_owned())
        .child(
            div()
                .size_full()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(crate::sidebar::RAIL_AVATAR_SIZE))
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(if selected {
                            theme.accent
                        } else if keyboard_focused {
                            theme.focus
                        } else {
                            theme.border
                        })
                        .bg(theme.raised)
                        .text_size(px(META_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(initial)
                        .child(
                            div()
                                .absolute()
                                .right(px(0.))
                                .bottom(px(0.))
                                .child(status_dot(status, &theme)),
                        ),
                ),
        )
        .on_click(move |_, _, cx| {
            let _ = shell.update(cx, |shell, cx| {
                shell.selected_index = Some(index);
                shell.rail_index = index;
                shell.set_destination(AppDestination::Seats, cx);
                cx.notify();
            });
        })
}

pub(super) fn rail_destination_button(
    theme: &Theme,
    active: bool,
    icon: IconName,
    label: &'static str,
    shell: gpui::WeakEntity<AppShell>,
    destination: AppDestination,
    unavailable_tooltip: Option<&'static str>,
) -> impl IntoElement {
    let available = unavailable_tooltip.is_none();
    let theme = *theme;
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            HullRow::new(
                match destination {
                    AppDestination::Routines => "rail-routines",
                    AppDestination::UserModel => "rail-user-model",
                    _ => "rail-destination",
                },
                &theme,
            )
            .selected(active)
            .focusable()
            .size(px(crate::sidebar::RAIL_BUTTON))
            .flex()
            .items_center()
            .justify_center()
            .accessibility_label(label)
            .tooltip(label)
            .when(!available, |row| {
                row.opacity(0.5)
                    .tooltip(unavailable_tooltip.unwrap_or(label))
            })
            .child(Icon::new(icon).size(px(16.)).text_color(theme.text_muted))
            .on_click(move |_, window, cx| {
                if available {
                    let _ = shell.update(cx, |shell, cx| match destination {
                        AppDestination::Routines => shell.open_routines(window, cx),
                        AppDestination::UserModel => shell.open_user_model(window, cx),
                        _ => {}
                    });
                }
            }),
        )
}

pub(super) fn rail_inbox_button(theme: &Theme, active: bool) -> impl IntoElement {
    let theme = *theme;
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            HullRow::new("rail-inbox", &theme)
                .selected(active)
                .focusable()
                .size(px(crate::sidebar::RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .accessibility_label("Inbox")
                .tooltip("Inbox")
                .child(
                    Icon::new(IconName::Inbox)
                        .size(px(16.))
                        .text_color(theme.text_muted),
                )
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
                }),
        )
}

fn loading_main(
    snapshot: &AppSnapshot,
    theme: &Theme,
    scroll_handle: &gpui::ScrollHandle,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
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
                                        h_flex()
                                            .items_center()
                                            .gap(px(spacing::XS))
                                            .child(
                                                Button::new("project-loading-routines")
                                                    .label("Routines")
                                                    .small()
                                                    .ghost()
                                                    .h(px(CONTROL_HEIGHT))
                                                    .rounded(px(CONTROL_RADIUS))
                                                    .disabled(true),
                                            )
                                            .child(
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
                    .child(loading_section_placeholder("Active work", theme, 3, None))
                    .child(loading_section_placeholder(
                        "Needs you",
                        theme,
                        2,
                        Some(PROJECT_HOME_DECISION_ROW_HEIGHT),
                    )),
            ),
        )
}

fn loading_section_placeholder(
    title: &'static str,
    theme: &Theme,
    row_count: usize,
    fixed_row_height: Option<f32>,
) -> impl IntoElement {
    let mut list = div()
        .w_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme.border)
        .rounded(px(SURFACE_RADIUS))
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
        theme,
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
    theme: &Theme,
    loading_scroll_handle: &gpui::ScrollHandle,
    project_notice: Option<&str>,
    cx: &mut Context<AppShell>,
) -> gpui::Div {
    let content = match snapshot.screen {
        AppScreen::NoProject => empty_state(
            "No project open",
            "Choose a folder to add a project.",
            theme,
        )
        .child(
            Button::new("empty-open-folder")
                .label("Open folder")
                .when_some(Keystroke::parse("secondary-o").ok(), |button, shortcut| {
                    button.child(Kbd::new(shortcut))
                })
                .primary()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.create_project_from_picker(cx);
                })),
        )
        .child({
            let settings = cx.entity().downgrade();
            Button::new("empty-provider-settings")
                .label("Sign in to a provider")
                .ghost()
                .text_color(theme.accent)
                .on_click(move |_, window, cx| {
                    let _ = settings.update(cx, |shell, cx| shell.open_settings(window, cx));
                })
        })
        .when_some(project_notice, |state, notice| {
            state.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(notice.to_owned()),
            )
        }),
        AppScreen::Loading => {
            div()
                .flex_1()
                .h_full()
                .child(loading_main(snapshot, theme, loading_scroll_handle, cx))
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
                theme,
                cx.listener(|this, _, _, cx| this.request_project_load(cx)),
            ))),
        AppScreen::NoSeats => empty_state(
            "No seats yet",
            "Seats appear here after they join this project.",
            theme,
        ),
        AppScreen::Disconnected => div().size_full().flex().flex_col().child(empty_state(
            "Select a seat",
            "Choose a seat from the sidebar.",
            theme,
        )),
        AppScreen::Populated => empty_state(
            "Select a seat",
            "Choose a seat from the sidebar to view its activity.",
            theme,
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

pub(super) fn detail_header(
    seat: &AppSeat,
    layout: DetailLayout,
    theme: &Theme,
    fullscreen: bool,
) -> impl IntoElement {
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
        .child(detail_status_pill(
            AppSeatStatus::Unknown,
            "Unavailable",
            theme,
        ))
        .child(disabled_detail_action())
}

pub(super) fn detail_status_pill(
    status: AppSeatStatus,
    label: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .h(px(24.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.status_mark_color(status, true))
        .flex_shrink_0()
        .when(status != AppSeatStatus::Unknown, |pill| {
            pill.child(status_mark(status, theme.status_mark_color(status, true)))
        })
        .child(label)
}

pub(super) fn status_mark(status: AppSeatStatus, color: gpui::Rgba) -> impl IntoElement {
    svg()
        .path(status_mark_path(status))
        .size(px(16.))
        .text_color(color)
}

pub(super) fn status_dot(status: AppSeatStatus, theme: &Theme) -> impl IntoElement {
    div()
        .size(px(crate::sidebar::STATUS_DOT_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme.status_mark_color(status, theme.increase_contrast))
}

pub(super) fn status_mark_path(status: AppSeatStatus) -> &'static str {
    match status {
        AppSeatStatus::Running => "status/running.svg",
        AppSeatStatus::Waiting => "status/waiting.svg",
        AppSeatStatus::Idle | AppSeatStatus::Unknown => "status/idle.svg",
        AppSeatStatus::Failed => "status/failed.svg",
        AppSeatStatus::Stale => "status/stale.svg",
        AppSeatStatus::Human => "status/you.svg",
    }
}

pub(super) fn disabled_detail_action() -> impl IntoElement {
    Button::new("seat-control-unavailable")
        .label("Control")
        .small()
        .outline()
        .disabled(true)
        .accessibility_label("Control unavailable without a live seat")
}

pub(super) fn empty_state(title: &'static str, body: &'static str, theme: &Theme) -> gpui::Div {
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
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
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

pub(super) fn disconnected_banner(theme: &Theme) -> impl IntoElement {
    div()
        .h(px(CONTROL_HEIGHT))
        .w_full()
        .pl(px(10.))
        .pr(px(spacing::SM))
        .border_l_2()
        .border_color(theme.status_waiting)
        .flex()
        .items_center()
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.status_waiting)
        .child("Lost connection to Hull · showing the last known state · Reconnecting…")
}
