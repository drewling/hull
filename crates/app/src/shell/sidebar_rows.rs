use super::*;

pub(super) fn seats_retry_row(theme: &Theme, shell: &gpui::WeakEntity<AppShell>) -> AnyElement {
    let weak = shell.clone();
    h_flex()
        .w_full()
        .h(px(crate::sidebar::ROW_HEIGHT))
        .px(px(crate::theme::spacing::MD))
        .gap(px(crate::theme::spacing::SM))
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .child("Couldn't load seats")
        .child(
            Button::new("retry-sidebar-seats")
                .label("Retry")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, AppShell::retry_sidebar_seats);
                }),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines, clippy::fn_params_excessive_bools)]
pub(super) fn project_switcher_header(
    project_name: &str,
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<ProjectId>,
    sidebar_width: f32,
    project_command_busy: bool,
    menu_open: bool,
    focused: bool,
    appearance_override: Option<WindowAppearance>,
    increase_contrast: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    switcher_menu: Rc<RefCell<Option<Entity<PopupMenu>>>>,
) -> AnyElement {
    let compact = sidebar_width <= SIDEBAR_RAIL_WIDTH;
    let trigger_inset = if compact {
        (SIDEBAR_RAIL_WIDTH - crate::sidebar::RAIL_BUTTON) / 2.0
    } else {
        crate::theme::SIDEBAR_HEADER_INSET_X
    };
    let trigger_width = sidebar_width - trigger_inset * 2.0;
    let menu_width = if compact {
        (SIDEBAR_WIDTH - 8.0).min(360.0)
    } else {
        trigger_width.min(360.0)
    };
    let project_names = projects
        .iter()
        .filter(|project| project.archived_at.is_none())
        .map(|project| (project.id, project.name.clone()))
        .collect::<Vec<_>>();
    let menu_shell = shell.clone();
    let button = Button::new("hull-project-switcher")
        .ghost()
        .w(px(trigger_width))
        .h(px(crate::theme::SIDEBAR_HEADER_HEIGHT))
        .mx(px(trigger_inset))
        .mt(px(8.))
        .mb(px(4.))
        .px(px(0.))
        .when(compact, gpui::Styled::justify_center)
        .when(compact, |this| this.px(px(0.)))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .justify_start()
        .when(compact, gpui::Styled::justify_center)
        .when(focused, |this| this.border_1().border_color(theme.focus))
        .when(menu_open, |this| this.bg(theme.selected))
        .focus(|style| style.border_1().border_color(theme.focus))
        .accessibility_label(format!(
            "Project switcher, {project_name}. Press Command-Shift-O to open."
        ))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .when(compact, gpui::Styled::justify_center)
                .gap(px(crate::theme::SIDEBAR_HEADER_GAP))
                .child(
                    div()
                        .size(px(crate::theme::SIDEBAR_MARK_BOX_SIZE))
                        .rounded(px(crate::theme::CONTROL_RADIUS))
                        .bg(theme.raised)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            svg()
                                .data(include_bytes!(
                                    "../../../../assets/icon/Hull.icon/Assets/icon.svg"
                                ))
                                .size(px(crate::theme::SIDEBAR_MARK_GLYPH_SIZE))
                                .text_color(theme.text_muted),
                        ),
                )
                .when(!compact, |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(crate::theme::SIDEBAR_WORDMARK_SIZE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(project_name.to_owned()),
                    )
                })
                .when(!compact, |this| {
                    this.child(
                        Icon::new(IconName::ChevronsUpDown)
                            .size(px(12.))
                            .text_color(theme.text_faint),
                    )
                }),
        );
    let menu_builder = Rc::new(
        move |menu: gpui_component::menu::PopupMenu,
              window: &mut Window,
              cx: &mut Context<gpui_component::menu::PopupMenu>| {
            let mut menu = menu
                .min_w(px(menu_width))
                .max_w(px(menu_width))
                .item(PopupMenuItem::new("Local").disabled(true))
                .separator()
                .label("Projects");
            for (project, name) in project_names.iter().cloned() {
                let weak = menu_shell.clone();
                let project_name = name.clone();
                menu = menu.item(
                    PopupMenuItem::element({
                        let display_name = name.clone();
                        let tooltip_name = name.clone();
                        let label_width = (menu_width - 64.0).max(0.0);
                        move |_, _| {
                            let tooltip_name = tooltip_name.clone();
                            h_flex().w_full().min_w_0().child(
                                div()
                                    .id(format!("project-switcher-label-{project}"))
                                    .flex_1()
                                    .min_w_0()
                                    .max_w(px(label_width))
                                    .truncate()
                                    .child(display_name.clone())
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tooltip_name.clone()).build(window, cx)
                                    }),
                            )
                        }
                    })
                    .checked(selected_project == Some(project))
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |shell, cx| {
                            shell.switch_project(project, project_name.clone(), cx);
                        });
                    }),
                );
            }
            let weak_add = menu_shell.clone();
            menu = menu
                .separator()
                .item(
                    PopupMenuItem::new("Add project…")
                        .disabled(project_command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak_add.update(cx, AppShell::create_project_from_picker);
                        }),
                )
                .separator();

            let system_shell = menu_shell.clone();
            let light_shell = menu_shell.clone();
            let dark_shell = menu_shell.clone();
            let contrast_shell = menu_shell.clone();
            menu = menu.submenu("Appearance", window, cx, move |appearance_menu, _, _| {
                appearance_menu
                    .item(
                        PopupMenuItem::new("System")
                            .checked(appearance_override.is_none())
                            .on_click({
                                let weak = system_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.set_appearance_override(None, cx);
                                    });
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Light")
                            .checked(appearance_override == Some(WindowAppearance::Light))
                            .on_click({
                                let weak = light_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.set_appearance_override(
                                            Some(WindowAppearance::Light),
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Dark")
                            .checked(appearance_override == Some(WindowAppearance::Dark))
                            .on_click({
                                let weak = dark_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.set_appearance_override(
                                            Some(WindowAppearance::Dark),
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Increase contrast")
                            .checked(increase_contrast)
                            .on_click({
                                let weak = contrast_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.ui.increase_contrast = !shell.ui.increase_contrast;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
            });

            menu.item(PopupMenuItem::new("About Hull").action(Box::new(crate::ShowAbout)))
                .separator()
                .item(PopupMenuItem::new("Quit Hull").action(Box::new(crate::Quit)))
        },
    );

    let popover_shell = shell.clone();
    let content_menu = switcher_menu.clone();
    let open_menu = switcher_menu;
    Popover::new("hull-project-switcher-popover")
        .appearance(false)
        .overlay_closable(false)
        .trigger(button)
        .anchor(Anchor::TopLeft)
        .open(menu_open)
        .content(move |_, window, cx| {
            if let Some(menu) = content_menu.borrow().clone() {
                return menu;
            }
            let builder = menu_builder.clone();
            let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                builder(menu, window, cx)
            });
            let focus_menu = menu.clone();
            window.on_next_frame(move |window, cx| {
                let focus_handle = focus_menu.focus_handle(cx);
                focus_handle.focus(window, cx);
                // PopupMenu's first Down selects the non-interactive identity row.
                // Advance twice so the open menu visibly highlights the first project.
                if let Ok(down) = Keystroke::parse("down") {
                    window.dispatch_keystroke(down.clone(), cx);
                    window.dispatch_keystroke(down, cx);
                }
            });
            let popover = cx.entity().downgrade();
            window
                .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                    if let Some(popover) = popover.upgrade() {
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }
                })
                .detach();
            *content_menu.borrow_mut() = Some(menu.clone());
            menu
        })
        .on_open_change(move |open, _, cx| {
            let open = *open;
            if !open {
                *open_menu.borrow_mut() = None;
            }
            let _ = popover_shell.update(cx, |shell, cx| {
                shell.ui.switcher_open = open;
                cx.notify();
            });
        })
        .into_any_element()
}

#[allow(clippy::too_many_lines)]
pub(super) fn seat_row(
    index: usize,
    seat: AppSeat,
    tree_depth: u16,
    theme: &Theme,
    state: RowState,
    focus_handle: Option<&FocusHandle>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let RowState {
        selected,
        keyboard_focused,
    } = state;
    let AppSeat {
        id: _,
        name,
        current_task,
        status,
        age,
        activity_detail,
        held,
        pod: _,
    } = seat;
    let task = current_task.filter(|task| !task.trim().is_empty());
    let has_task = task.is_some();
    let tooltip_text = seat_accessibility_label(&name, status.label(), held, &activity_detail);
    let age = if status == AppSeatStatus::Running {
        age
    } else {
        String::new()
    };
    let name = name.clone();
    let mut row = crate::hull_row::HullRow::new(("seat-row", index), theme)
        .selected(selected)
        .keyboard_focused(keyboard_focused)
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .accessibility_label(tooltip_text.clone())
        .tooltip(tooltip_text.clone())
        .h(px(if has_task { 44.0 } else { 28.0 }))
        .pl(px(crate::theme::SIDEBAR_TREE_LABEL_INSET
            + crate::theme::spacing::MD
                * f32::from(tree_depth.saturating_sub(1))))
        .pr(px(8.0))
        .py_0()
        .items_center()
        .text_size(px(13.0))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(if has_task { 2.0 } else { 0.0 }))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(16.0))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .child(status_dot(status, theme)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(name),
                        )
                        .when(!age.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_faint)
                                    .child(age),
                            )
                        }),
                )
                .when_some(task, |this, task| {
                    this.child(
                        div()
                            .pl(px(24.0))
                            .w_full()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(task),
                    )
                }),
        )
        .on_click(on_click);
    if let Some(focus_handle) = focus_handle {
        row = row.track_focus(focus_handle).focusable();
    }
    row
}

pub(super) fn truncate_seat_name(name: &str, max_chars: usize) -> String {
    let chars = name.chars().collect::<Vec<_>>();
    if chars.len() <= max_chars || max_chars < 2 {
        return name.to_owned();
    }

    let visible_chars = max_chars - 1;
    if seat_name_has_id_suffix(name) {
        let prefix_chars = visible_chars.div_ceil(2);
        let suffix_chars = visible_chars - prefix_chars;
        let prefix = chars[..prefix_chars].iter().collect::<String>();
        let suffix = chars[chars.len() - suffix_chars..]
            .iter()
            .collect::<String>();
        format!("{prefix}…{suffix}")
    } else {
        let prefix = chars[..visible_chars].iter().collect::<String>();
        format!("{prefix}…")
    }
}

pub(super) fn seat_name_has_id_suffix(name: &str) -> bool {
    let suffix = name.rsplit(['-', '_']).next().unwrap_or(name);
    !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_digit())
}

pub(super) fn seat_accessibility_label(
    name: &str,
    primary_status: &str,
    held: Option<u64>,
    activity_detail: &str,
) -> String {
    if let Some(held) = held.filter(|count| *count > 0) {
        format!("{name}, {primary_status}, {held} messages waiting, {activity_detail}")
    } else {
        format!("{name}, {primary_status}, {activity_detail}")
    }
}

pub(super) fn keyboard_row_is_focused(
    navigation_active: bool,
    rail_index: usize,
    row_index: usize,
) -> bool {
    navigation_active && rail_index == row_index
}

pub(super) fn step_roster_index(index: usize, count: usize, forward: bool) -> usize {
    crate::list_nav::step_clamped(Some(index), count, if forward { 1 } else { -1 }).unwrap_or(0)
}

pub(super) fn project_switcher_only(
    width: f32,
    snapshot: &AppSnapshot,
    theme: &Theme,
    switcher: AnyElement,
    provider_usage: &[crate::provider_usage::ProviderUsage],
    conversation_row: AnyElement,
) -> impl IntoElement {
    div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .child(switcher)
        .child(conversation_row)
        .when(width > SIDEBAR_RAIL_WIDTH, |sidebar| {
            sidebar
                .child(
                    div()
                        .px(px(16.))
                        .py(px(12.))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Recent projects"),
                )
                .children(snapshot.recent_projects.iter().map(|project| {
                    div()
                        .h(px(SEAT_ROW_HEIGHT))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .child(project.clone())
                }))
                .child(provider_usage_footer(provider_usage, theme))
        })
}
