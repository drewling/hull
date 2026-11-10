use super::*;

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
pub(in crate::shell) fn sidebar(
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

pub(in crate::shell) fn settings_sidebar_row(
    theme: &Theme,
    active: bool,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    HullRow::new("sidebar-settings", theme)
        .selected(active)
        .h(px(36.))
        .w_full()
        .items_center()
        .px(px(crate::theme::SIDEBAR_ROW_PAD_X))
        .text_size(px(BODY_SIZE))
        .accessibility_label("Settings and shortcuts")
        .on_click(move |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| {
                shell.open_settings_from_interaction(window, cx);
            });
        })
        .child(
            h_flex()
                .h(px(28.))
                .gap(px(crate::theme::SIDEBAR_STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::theme::SIDEBAR_STATUS_SLOT))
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

pub(in crate::shell) fn sidebar_seat_roster(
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

pub(in crate::shell) fn projects_status(text: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(crate::theme::SIDEBAR_HEADER_INSET_X))
        .py(px(8.))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(text.to_owned())
}

pub(in crate::shell) fn project_rename_overlay(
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
pub(in crate::shell) fn inbox_row(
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
        .px(px(crate::theme::SIDEBAR_ROW_PAD_X))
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
                .gap(px(crate::theme::SIDEBAR_STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::theme::SIDEBAR_STATUS_SLOT))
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

pub(in crate::shell) fn visible_inbox_count(
    count: crate::decisions::InboxCountState,
) -> Option<usize> {
    match count {
        crate::decisions::InboxCountState::Ready(count) if count > 0 => Some(count),
        crate::decisions::InboxCountState::Loading
        | crate::decisions::InboxCountState::Ready(_)
        | crate::decisions::InboxCountState::Failed => None,
    }
}

pub(in crate::shell) fn inbox_count_is_unknown(count: crate::decisions::InboxCountState) -> bool {
    count == crate::decisions::InboxCountState::Failed
}

#[allow(
    clippy::too_many_arguments,
    reason = "Keeps compact sidebar state, project availability, callbacks, and row elements explicit without a one-use context wrapper."
)]
pub(in crate::shell) fn narrow_sidebar(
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
                .size(px(crate::theme::SIDEBAR_RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .accessibility_label("Settings and shortcuts")
                .tooltip("Settings and shortcuts")
                .child(settings_sidebar_icon(&theme, crate::theme::ICON_SIZE))
                .on_click(move |_, window, cx| {
                    let _ = settings_shell.update(cx, |shell, cx| {
                        shell.open_settings_from_interaction(window, cx);
                    });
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

pub(in crate::shell) fn rail_seat_row(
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
        .size(px(crate::theme::SIDEBAR_RAIL_BUTTON))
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
                        .size(px(crate::theme::SIDEBAR_RAIL_AVATAR_SIZE))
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
                        .when(status == AppSeatStatus::Running, |avatar| {
                            avatar.child(
                                div()
                                    .absolute()
                                    .right(px(0.))
                                    .bottom(px(0.))
                                    .child(status_dot(status, &theme)),
                            )
                        }),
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

pub(in crate::shell) fn rail_destination_button(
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
            .size(px(crate::theme::SIDEBAR_RAIL_BUTTON))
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

pub(in crate::shell) fn rail_inbox_button(theme: &Theme, active: bool) -> impl IntoElement {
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
                .size(px(crate::theme::SIDEBAR_RAIL_BUTTON))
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
