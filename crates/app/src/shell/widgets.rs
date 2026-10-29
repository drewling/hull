use super::project_badge::{ProjectBadge, project_count_badge};
use super::sidebar_rendering::project_list_rows;
use super::*;
use gpui::StatefulInteractiveElement;
use gpui::uniform_list;

#[derive(Clone, Copy)]
pub(super) enum SidebarOverlayAnchor {
    Sidebar,
    Rail,
}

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
    away_status: crate::away_footer::AwayFooterStatus,
    away_busy: bool,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    switcher: AnyElement,
    provider_usage: &[crate::provider_usage::ProviderUsage],
    anchor: SidebarOverlayAnchor,
) -> impl IntoElement {
    let anchored_to_rail = matches!(anchor, SidebarOverlayAnchor::Rail);
    let top = if anchored_to_rail {
        TITLEBAR_HEIGHT
    } else {
        0.0
    };
    let width = if anchored_to_rail {
        crate::sidebar::PROJECT_OVERLAY_WIDTH
    } else {
        SIDEBAR_WIDTH
    };
    let height = (window.bounds().size.height - px(top)).max(px(0.));
    let focused_handle = selection
        .overlay_focus
        .as_ref()
        .map(|(_, focus)| focus.clone());
    let mut overlay_selection = selection.clone();
    if !anchored_to_rail {
        overlay_selection.overlay_focus = None;
    }
    let content = sidebar(
        window,
        cx,
        width,
        false,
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
        away_status,
        away_busy,
        theme,
        &overlay_selection,
        shell,
        provider_usage,
        switcher,
    );
    let panel = super::sidebar_overlay_rendering::sidebar_panel(
        content.into_any_element(),
        width,
        height,
        anchored_to_rail,
        theme,
    );

    if anchored_to_rail {
        gpui::deferred(
            gpui::anchored()
                .anchor(gpui::Anchor::TopLeft)
                .position(gpui::point(px(SIDEBAR_RAIL_WIDTH), px(top)))
                .child(panel),
        )
        .priority(1)
        .into_any_element()
    } else {
        let mut overlay = div().absolute().top(px(0.)).left(px(0.)).h_full();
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
        overlay.child(panel).into_any_element()
    }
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

pub(super) fn truncate_palette_query(query: &str, max_chars: usize) -> String {
    let chars = query.chars().collect::<Vec<_>>();
    if chars.len() <= max_chars {
        return query.to_owned();
    }
    let prefix = chars[..max_chars.saturating_sub(1)]
        .iter()
        .collect::<String>();
    format!("{prefix}…")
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
    content_sized: bool,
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
    away_status: crate::away_footer::AwayFooterStatus,
    away_busy: bool,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    provider_usage: &[crate::provider_usage::ProviderUsage],
    switcher: AnyElement,
) -> impl IntoElement {
    let mut sidebar = div()
        .w(px(width))
        .when(!content_sized, gpui::Styled::h_full)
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
        shell,
    );
    if narrow {
        let project_home = selected_project
            .and_then(|project| project_home.filter(|home| home.project == project));
        return narrow_sidebar(
            snapshot,
            project_home,
            (away_status, away_busy),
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
                shell,
                &[],
                project_home,
                width,
                selection,
            ));
        if !projects
            .iter()
            .any(|project| project.archived_at.is_none() && selected_project == Some(project.id))
        {
            sidebar = sidebar.child(loading_sidebar(window, cx, theme, selection, shell));
        }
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
                shell,
                &[],
                project_home,
                width,
                selection,
            ))
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No seats yet"),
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
                shell,
                &snapshot.seats,
                project_home,
                width,
                selection,
            ));
    }
    if !selection.project_overlay_open {
        sidebar = sidebar.child(away_sidebar_row(
            theme,
            away_status,
            away_busy,
            false,
            shell.clone(),
        ));
    }
    sidebar = sidebar.child(settings_sidebar_row(
        theme,
        selection.destination == AppDestination::Settings,
        shell.clone(),
    ));
    sidebar.child(provider_usage_footer(provider_usage, theme))
}

fn away_sidebar_row(
    theme: &Theme,
    status: crate::away_footer::AwayFooterStatus,
    busy: bool,
    compact: bool,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    crate::away_footer::render(
        theme,
        status,
        compact,
        busy,
        move |requested, window, cx| {
            let _ = shell.update(cx, |shell, cx| {
                shell.request_away_mode(*requested, window, cx)
            });
        },
    )
}

pub(super) fn provider_usage_footer(
    providers: &[crate::provider_usage::ProviderUsage],
    theme: &Theme,
) -> impl IntoElement {
    div().when(!providers.is_empty(), |this| {
        this.w_full()
            .h(px(36.0))
            .mt_auto()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .border_t_1()
            .border_color(theme.border)
            .children(providers.iter().map(|provider| {
                crate::provider_usage::provider_chip(provider, theme).into_any_element()
            }))
    })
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
                        .child(
                            Icon::new(IconName::Settings)
                                .size(px(RAIL_ICON_SIZE))
                                .text_color(theme.text_faint),
                        ),
                )
                .child("Settings"),
        )
}

pub(super) fn sidebar_seat_roster(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    seats: &[(usize, AppSeat)],
    sidebar_width: f32,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> Vec<AnyElement> {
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
        overlay_focus: selection.overlay_focus.clone(),
        project_rail_focus: selection.project_rail_focus.clone(),
        project_tree_focus: selection.project_tree_focus.clone(),
        project_overlay_open: selection.project_overlay_open,
        project_tree_expanded: selection.project_tree_expanded,
        destination: selection.destination,
    };
    let weak_shell = shell.clone();
    entries
        .iter()
        .enumerate()
        .map(|(row_index, entry)| {
            let SidebarEntry::Seat {
                fixture_index,
                seat,
            } = entry;
            let seat_index = *fixture_index;
            let focus_handle = if selection.project_overlay_open {
                Some(
                    window
                        .use_keyed_state(
                            format!("sidebar-project-seat-focus-{seat_index}"),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone(),
                )
            } else {
                selection
                    .overlay_focus
                    .as_ref()
                    .filter(|(focused_index, _)| *focused_index == seat_index)
                    .map(|(_, handle)| handle.clone())
            };
            let weak_shell = weak_shell.clone();
            div()
                .w_full()
                .mt(px(if row_index == 0 { 0.0 } else { 2.0 }))
                .child(seat_row(
                    seat_index,
                    seat.clone(),
                    sidebar_width,
                    &theme,
                    RowState {
                        selected: selection.destination != AppDestination::Inbox
                            && selection.selected_index == Some(seat_index),
                        keyboard_focused: if selection.project_overlay_open {
                            focus_handle
                                .as_ref()
                                .is_some_and(|focus_handle| focus_handle.is_focused(window))
                        } else {
                            keyboard_row_is_focused(
                                selection.keyboard_navigation_active,
                                selection.rail_index,
                                seat_index,
                            )
                        },
                    },
                    focus_handle.as_ref(),
                    move |_, _, cx| {
                        let _ = weak_shell.update(cx, |shell, cx| {
                            shell.selected_index = Some(seat_index);
                            shell.started_seat_to_select = None;
                            shell.rail_index = seat_index;
                            shell.set_destination(AppDestination::Seats, cx);
                            cx.notify();
                        });
                    },
                ))
                .into_any_element()
        })
        .collect()
}

pub(super) fn projects_status(text: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(16.))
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
        .h(px(28.))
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
                .h(px(28.))
                .w_full()
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex()
                        .justify_center()
                        .child(Icon::new(IconName::Inbox).size(px(14.)).text_color(muted)),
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

pub(super) fn narrow_sidebar(
    snapshot: &AppSnapshot,
    project_home: Option<&crate::project_home::ProjectHomeModel>,
    away: (crate::away_footer::AwayFooterStatus, bool),
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    header: (AnyElement, AnyElement),
) -> gpui::Div {
    let (switcher, conversation_row) = header;
    let destination = selection.destination;
    let theme = *theme;
    let needs_you_badge = project_home.and_then(|home| match &home.needs_you {
        crate::project_home::ProjectHomeSection::Ready(section) if !section.rows.is_empty() => {
            Some(if section.next.is_some() {
                ProjectBadge::Dot
            } else {
                ProjectBadge::Count(section.rows.len())
            })
        }
        _ => None,
    });
    let (status_unconfirmed, unconfirmed_seat_ids) =
        super::sidebar_rendering::sidebar_unconfirmed_seat_state(project_home);
    let settings_shell = shell.clone();
    let rail_seats = rail_seat_list(
        snapshot,
        status_unconfirmed,
        &unconfirmed_seat_ids,
        selection,
        shell,
        &theme,
    );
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
            shell.clone(),
        ))
        .child(projects_rail_button(
            &theme,
            selection,
            needs_you_badge,
            shell,
        ))
        .child(rail_destination_button(
            &theme,
            destination == AppDestination::Routines,
            IconName::Calendar,
            "Routines",
            shell.clone(),
            AppDestination::Routines,
        ))
        .child(rail_destination_button(
            &theme,
            destination == AppDestination::UserModel,
            IconName::CircleUser,
            "What Hull has learned",
            shell.clone(),
            AppDestination::UserModel,
        ))
        .child(rail_seats)
        .child(away_sidebar_row(
            &theme,
            away.0,
            away.1,
            true,
            shell.clone(),
        ))
        .child(
            div()
                .w(px(SIDEBAR_RAIL_WIDTH))
                .h(px(crate::sidebar::RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    HullRow::new("rail-settings", &theme)
                        .focusable()
                        .size(px(crate::sidebar::RAIL_BUTTON))
                        .flex()
                        .items_center()
                        .justify_center()
                        .accessibility_label("Settings and shortcuts")
                        .tooltip("Settings and shortcuts")
                        .child(
                            Icon::new(IconName::Settings)
                                .size(px(RAIL_ICON_SIZE))
                                .text_color(theme.text_faint),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = settings_shell.update(cx, |shell, cx| {
                                shell.project_overlay_open = false;
                                shell.project_overlay_return_focus = None;
                                shell.open_settings(window, cx);
                            });
                        }),
                ),
        )
}

pub(super) fn rail_seat_list(
    snapshot: &AppSnapshot,
    status_unconfirmed: bool,
    unconfirmed_seat_ids: &[String],
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    theme: &Theme,
) -> impl IntoElement {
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
    let destination = selection.destination;
    let rail_index = selection.rail_index;
    let selected_index = selection.selected_index;
    let keyboard_navigation_active = selection.keyboard_navigation_active;
    let theme = *theme;
    let seat_shell = shell.clone();
    uniform_list("seat-rail", statuses.len(), move |range, _window, _cx| {
        range
            .map(|index| {
                let (status, name) = statuses[index].clone();
                let selected =
                    destination != AppDestination::Inbox && selected_index == Some(index);
                let keyboard_focused = keyboard_row_is_focused(
                    keyboard_navigation_active && destination == AppDestination::Seats,
                    rail_index,
                    index,
                );
                div()
                    .w(px(SIDEBAR_RAIL_WIDTH))
                    .h(px(crate::sidebar::RAIL_BUTTON))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(rail_seat_row(
                        index,
                        status,
                        &name,
                        selected,
                        keyboard_focused,
                        seat_shell.clone(),
                        &theme,
                    ))
                    .into_any_element()
            })
            .collect::<Vec<_>>()
    })
    .flex_1()
    .w_full()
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
    let seat_label = format!("{name}, {} status", status.label().to_lowercase());
    HullRow::new(("seat-rail", index), &theme)
        .selected(selected)
        .keyboard_focused(keyboard_focused)
        .focusable()
        .size(px(crate::sidebar::RAIL_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .accessibility_label(seat_label.clone())
        .tooltip(seat_label)
        .child(
            div()
                .size_full()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(status_dot(status, &theme))
                .when(selected || keyboard_focused, |tile| {
                    tile.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(12.))
                            .w(px(2.))
                            .h(px(16.))
                            .bg(theme.accent),
                    )
                }),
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

fn projects_rail_button(
    theme: &Theme,
    selection: &SidebarSelection,
    needs_you_badge: Option<ProjectBadge>,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let trigger_focus = selection.project_rail_focus.clone();
    let tree_focus = selection.project_tree_focus.clone();
    let selected = selection.destination == AppDestination::ProjectHome
        || matches!(selection.destination, AppDestination::ProjectScope(_));
    let keyboard_trigger_focus = selection.project_rail_focus.clone();
    let keyboard_tree_focus = selection.project_tree_focus.clone();
    let keyboard_trigger = selection.project_rail_focus.clone();
    let click_shell = shell.clone();
    let keyboard_shell = shell.clone();
    let accessibility_label = match needs_you_badge {
        Some(ProjectBadge::Count(1)) => "Projects, 1 item needs your attention".to_owned(),
        Some(ProjectBadge::Count(count)) => {
            format!("Projects, {count} items need your attention")
        }
        Some(ProjectBadge::Dot) => "Projects, more than five items need your attention".to_owned(),
        None => "Projects".to_owned(),
    };
    let button = HullRow::new("rail-projects", theme)
        .selected(selected || selection.project_overlay_open)
        .focusable()
        .size(px(crate::sidebar::RAIL_BUTTON))
        .ml(px((SIDEBAR_RAIL_WIDTH - crate::sidebar::RAIL_BUTTON) / 2.))
        .rounded(px(CONTROL_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .track_focus(&trigger_focus)
        .child(
            Button::new("rail-projects-trigger")
                .ghost()
                .tab_stop(false)
                .size(px(crate::sidebar::RAIL_BUTTON))
                .p_0()
                .accessibility_label(accessibility_label)
                .tooltip("Projects")
                .child(
                    div()
                        .size(px(RAIL_ICON_SIZE))
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Folder)
                                .size(px(RAIL_ICON_SIZE))
                                .text_color(theme.text_muted),
                        )
                        .when_some(needs_you_badge, |tile, badge| {
                            tile.child(project_count_badge(badge, theme))
                        }),
                )
                .on_click(move |_, window, cx| {
                    let trigger_focus = trigger_focus.clone();
                    let tree_focus = tree_focus.clone();
                    let _ = click_shell.update(cx, |shell, cx| {
                        shell.project_overlay_open = !shell.project_overlay_open;
                        if shell.project_overlay_open {
                            shell.project_tree_expanded = true;
                            shell.project_overlay_return_focus = Some(trigger_focus);
                            cx.on_next_frame(window, move |_, window, cx| {
                                tree_focus.focus(window, cx);
                            });
                        } else {
                            shell.project_overlay_return_focus = None;
                            trigger_focus.focus(window, cx);
                        }
                        cx.notify();
                    });
                }),
        );
    div()
        .on_key_down(move |event, window, cx| {
            if event.is_held
                || !keyboard_trigger.is_focused(window)
                || !matches!(event.keystroke.key.as_str(), "enter" | "return")
            {
                return;
            }
            let _ = keyboard_shell.update(cx, |shell, cx| {
                shell.project_overlay_open = !shell.project_overlay_open;
                if shell.project_overlay_open {
                    shell.project_tree_expanded = true;
                    shell.project_overlay_return_focus = Some(keyboard_trigger_focus.clone());
                    let tree_focus = keyboard_tree_focus.clone();
                    cx.on_next_frame(window, move |_, window, cx| tree_focus.focus(window, cx));
                } else if let Some(trigger_focus) = shell.project_overlay_return_focus.take() {
                    trigger_focus.focus(window, cx);
                }
                cx.notify();
            });
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
}

pub(super) fn rail_destination_button(
    theme: &Theme,
    active: bool,
    icon: IconName,
    label: &'static str,
    shell: gpui::WeakEntity<AppShell>,
    destination: AppDestination,
) -> impl IntoElement {
    let theme = *theme;
    div()
        .h(px(crate::sidebar::RAIL_BUTTON))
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
            .child(
                Icon::new(icon)
                    .size(px(RAIL_ICON_SIZE))
                    .text_color(theme.text_muted),
            )
            .on_click(move |_, window, cx| {
                let _ = shell.update(cx, |shell, cx| {
                    shell.project_overlay_open = false;
                    shell.project_overlay_return_focus = None;
                    match destination {
                        AppDestination::Routines => shell.open_routines(window, cx),
                        AppDestination::UserModel => shell.open_user_model(window, cx),
                        _ => {}
                    }
                });
            }),
        )
}

pub(super) fn rail_inbox_button(
    theme: &Theme,
    active: bool,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let theme = *theme;
    div()
        .h(px(crate::sidebar::RAIL_BUTTON))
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
                        .size(px(RAIL_ICON_SIZE))
                        .text_color(theme.text_muted),
                )
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
                    let _ = shell.update(cx, |shell, _| {
                        shell.project_overlay_open = false;
                        shell.project_overlay_return_focus = None;
                    });
                }),
        )
}

pub(super) fn loading_sidebar(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> AnyElement {
    let scroll_handle = window
        .use_keyed_state("project-sidebar-list-scroll", cx, |_, _| {
            gpui::ScrollHandle::new()
        })
        .read(cx)
        .clone();
    let traversal = super::sidebar_keyboard::SidebarKeyboardTraversal::default();
    super::sidebar_rendering::project_navigation_rows(
        window,
        cx,
        theme,
        shell,
        selection,
        &scroll_handle,
        &traversal,
        0,
        &selection.project_tree_focus,
        0,
    )
    .into_any_element()
}

fn loading_main(
    snapshot: &AppSnapshot,
    theme: &Theme,
    scroll_handle: &gpui::ScrollHandle,
) -> impl IntoElement {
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
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(PAGE_TITLE_SIZE))
                                            .line_height(px(PAGE_TITLE_LINE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(project_name.to_owned()),
                                    )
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
                                                    .disabled(true),
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(spacing::MD))
                                    .children([96., 72., 64.].into_iter().map(|width| {
                                        div().w(px(width)).h(px(META_SIZE)).bg(theme.hover)
                                    })),
                            ),
                    )
                    .child(loading_section_placeholder("Needs you", theme, 2))
                    .child(loading_section_placeholder("Seats", theme, 5)),
            ),
        )
}

fn loading_section_placeholder(
    title: &'static str,
    theme: &Theme,
    row_count: usize,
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
        list = list.child(
            div()
                .w_full()
                .h(px(PROJECT_HOME_ROW_HEIGHT))
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .bg(theme.hover),
        );
    }
    super::project_home_rendering::project_home_section(title, list, theme)
}

pub(super) fn main_region(
    snapshot: &AppSnapshot,
    theme: &Theme,
    loading_scroll_handle: &gpui::ScrollHandle,
    cx: &mut Context<AppShell>,
) -> gpui::Div {
    let content = match snapshot.screen {
        AppScreen::NoProject => {
            empty_state("No project open", "Open a folder to see its seats.", theme)
        }
        AppScreen::Loading => {
            div()
                .flex_1()
                .h_full()
                .child(loading_main(snapshot, theme, loading_scroll_handle))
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
                        .child(format!("· {pod} · model unavailable")),
                ),
        )
        .child(detail_status_pill(seat, theme))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .flex_shrink_0()
                .child("cost unavailable"),
        )
        .child(disabled_detail_action("Control", theme))
}

pub(super) fn detail_status_pill(seat: &AppSeat, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(24.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.status_mark_color(seat.status, true))
        .flex_shrink_0()
        .child(status_mark(
            seat.status,
            theme.status_mark_color(seat.status, true),
        ))
        .child(seat.status.label())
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

pub(super) fn disabled_detail_action(label: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(CONTROL_HEIGHT))
        .px(px(spacing::XS))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .text_size(px(META_SIZE))
        .text_color(theme.text_faint)
        .flex_shrink_0()
        .child(label)
}

pub(super) fn empty_state(title: &'static str, body: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(spacing::XS))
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
        .child("Lost connection to the Hull runtime · showing last known state · Reconnecting…")
}
