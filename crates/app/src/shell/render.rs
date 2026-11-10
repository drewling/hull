use super::palette_rendering::app_shell_palette_overlay;
use super::project_home_rendering::{ProjectHomeViewInput, project_home_view, project_scope_view};
use super::widgets::{
    detail_header, empty_state, main_region, new_work_started_notice, no_project_empty_state,
    project_rename_overlay, sidebar, sidebar_overlay,
};
use super::*;
use crate::components::{error_state_with_debug_selector, loading_state, page_title};
use crate::settings_view::SettingsView;
use crate::theme::ActiveHullTheme as _;
use gpui_kit::TestSupportExt;

fn render_titlebar(
    layout: ShellLayout,
    selected_seat: Option<&AppSeat>,
    detail_layout: DetailLayout,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let mut titlebar = div()
        .h(px(TITLEBAR_HEIGHT))
        .w_full()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.border)
        .text_color(theme.text)
        .text_size(px(BODY_SIZE))
        .font_family(".AppleSystemUIFont");
    if layout.narrow {
        titlebar = titlebar.child(
            div()
                .w(px(SIDEBAR_RAIL_WIDTH))
                .h_full()
                .flex_shrink_0()
                .bg(theme.surface),
        );
    } else if layout.sidebar_visible {
        titlebar = titlebar.child(
            div()
                .w(px(layout.sidebar_width))
                .h_full()
                .flex_shrink_0()
                .bg(theme.surface)
                .border_r_1()
                .border_color(theme.border),
        );
    }

    if let Some(seat) = selected_seat {
        titlebar = titlebar.child(detail_header(seat, detail_layout, layout.fullscreen, cx));
    } else {
        titlebar = titlebar.child(div().flex_1().h_full().bg(theme.bg));
    }
    titlebar.into_any_element()
}

impl Render for AppShell {
    #[allow(
        clippy::too_many_lines,
        reason = "Keeps shell layer composition and input/focus dispatch in one ordered render pass."
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let narrow = window.bounds().size.width < px(960.);
        let (project_switcher, roster, _detail) = focus_ring_visibility(&self.ui.roster, narrow);
        let sidebar_width = if narrow {
            SIDEBAR_RAIL_WIDTH
        } else {
            SIDEBAR_WIDTH
        };

        let sidebar_visible = sidebar_is_visible(
            narrow,
            self.ui.roster.sidebar_overlay,
            self.ui.roster.wide_sidebar_visibility,
        );

        let detail_layout = DetailLayout {
            name_limit: if window.bounds().size.width < px(1_100.) {
                18
            } else {
                32
            },
            rail_mode: narrow,
            sidebar_visible,
        };
        let fullscreen = window.is_fullscreen();
        let layout = ShellLayout {
            narrow,
            sidebar_visible,
            sidebar_width,
            fullscreen,
        };
        let focus = FocusVisibility {
            project_switcher,
            roster,
        };

        let titlebar = render_titlebar(
            layout,
            self.selected_index
                .filter(|_| self.destination == AppDestination::Seats)
                .and_then(|index| self.snapshot.seats.get(index))
                .filter(|seat| {
                    self.destination != AppDestination::Seats
                        || !self
                            .runtime_seats
                            .iter()
                            .any(|runtime_seat| runtime_seat.seat.to_string() == seat.id)
                }),
            detail_layout,
            cx,
        );

        self.initialize_inbox(window, cx);
        if self.destination == AppDestination::HullConversation
            && self.hull_conversation.is_none()
            && self.runtime_host.is_some()
        {
            self.open_hull_conversation(window, cx);
        }
        self.initialize_new_work(window, cx);
        let body = self.render_body(layout, focus, window, cx);
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(titlebar)
            .child(body);
        if let Some(composer) = &self.new_work {
            root = root.child(composer.clone());
        }
        #[cfg(feature = "offscreen-capture")]
        if let Some(composer) = &self.capture_new_work_recording {
            root = root.child(composer.clone());
        }
        if self.palette.is_open() {
            root = root.child(app_shell_palette_overlay(
                &self.palette,
                self.palette_notice.as_deref(),
                window,
                cx.entity().downgrade(),
                &self.palette_scroll_handle,
                cx,
            ));
        }
        #[cfg(feature = "offscreen-capture")]
        let show_new_work_notice = self.capture_new_work_recording.is_none();
        #[cfg(not(feature = "offscreen-capture"))]
        let show_new_work_notice = true;
        if show_new_work_notice && let Some(notice) = &self.new_work_notice {
            root = root.child(new_work_started_notice(notice, cx));
        }
        if self.rename_project.is_some() {
            root = root.child(project_rename_overlay(
                &self.rename_input,
                cx.entity().downgrade(),
                cx,
            ));
        }
        root.on_action(
            cx.listener(|this, _: &crate::decisions_view::ShowInbox, window, cx| {
                this.enter_inbox(window, cx);
                if let Some(inbox) = &this.inbox {
                    inbox.update(cx, |inbox, cx| inbox.focus(window, cx));
                }
                cx.notify();
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::keymap::OpenSettings, window, cx| {
                this.open_settings_from_interaction(window, cx);
            }),
        )
        .track_focus(&self.focus_handle)
        .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
            if this.destination == AppDestination::Settings
                && let Some(shortcuts) = this.settings_view.as_ref()
            {
                shortcuts.update(cx, SettingsView::cancel_recording_for_pointer_down);
            }
            this.clear_keyboard_navigation(cx);
        }))
        .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            if this.destination == AppDestination::Settings
                && let Some(shortcuts) = this.settings_view.as_ref()
                && shortcuts.read(cx).is_recording()
            {
                shortcuts.update(cx, |view, cx| {
                    view.intercept_recording_key(event, window, cx);
                });
                cx.stop_propagation();
                return;
            }
            let palette_shortcut = cx.try_global::<KeymapState>().is_some_and(|state| {
                keymap::matches_state(event, ActionId::OpenCommandPalette, state)
            });
            if this.palette.is_open() || palette_shortcut {
                this.handle_key_down(event, window, cx);
                cx.stop_propagation();
            }
        }))
        .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
            this.handle_key_up(event, window, cx);
        }))
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            this.handle_key_down(event, window, cx);
        }))
    }
}
impl AppShell {
    #[allow(
        clippy::too_many_lines,
        reason = "Keeps mutually exclusive top-level destination layouts in their established order."
    )]
    fn render_body(
        &mut self,
        layout: ShellLayout,
        focus: FocusVisibility,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let mut body = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .w_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .font_family(".AppleSystemUIFont");

        if layout.sidebar_visible {
            let selected_project = self
                .runtime_data
                .as_ref()
                .map(RuntimeProjectData::project)
                .or_else(|| {
                    if self.capture_mode {
                        self.project_items.first().map(|project| project.id)
                    } else {
                        None
                    }
                });
            body = body.child(sidebar(
                window,
                cx,
                layout.sidebar_width,
                layout.narrow,
                &self.snapshot,
                &self.project_items,
                selected_project,
                self.project_home.as_ref(),
                self.project_list_loading,
                self.project_list_error,
                self.project_list_next_offset,
                self.project_command_task.is_some(),
                self.project_menu,
                self.project_notice.as_deref(),
                self.inbox_count,
                &SidebarSelection {
                    rail_index: self.rail_index,
                    keyboard_navigation_active: focus.roster,
                    selected_index: self.selected_index,
                    hull_conversation_unread: self.hull_conversation_unread,
                    away: self.away.sidebar_selection(),
                    overlay_focus: focus
                        .roster
                        .then(|| (self.rail_index, self.overlay_focus_handle.clone())),
                    destination: self.destination,
                },
                cx.entity().downgrade(),
                project_switcher_header(
                    self.snapshot.project_name.as_deref().unwrap_or("Hull"),
                    &self.project_items,
                    selected_project,
                    layout.sidebar_width,
                    self.project_command_task.is_some(),
                    self.ui.switcher_open,
                    focus.project_switcher,
                    self.destination == AppDestination::Seats && self.selected_index.is_none(),
                    self.ui.appearance_override,
                    self.ui.increase_contrast,
                    &cx.entity().downgrade(),
                    self.switcher_menu.clone(),
                    cx,
                ),
            ));
        }

        let content = self.render_main_content(window, cx);
        let mut main_panel = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .track_focus(&self.main_content_focus)
            .tab_group()
            .tab_stop(false);
        if let Some(notice) = self.portable_import_notice.clone() {
            let dismiss = cx.entity().downgrade();
            let choose_folder = cx.entity().downgrade();
            let mut actions = div().flex().flex_wrap().items_center().gap(px(spacing::SM));
            if notice.choose_folder {
                actions = actions.child(
                    Button::new("portable-import-choose-folder")
                        .label("Choose another folder")
                        .primary()
                        .on_click(move |_, _, cx| {
                            let _ = choose_folder.update(cx, |shell, cx| {
                                shell.portable_import_notice = None;
                                shell.create_project_from_picker(cx);
                            });
                        }),
                );
            }
            actions = actions.child(
                div().flex_1().flex().justify_end().child(
                    Button::new("portable-import-dismiss")
                        .label("Dismiss")
                        .ghost()
                        .small()
                        .on_click(move |_, _, cx| {
                            let _ = dismiss.update(cx, |shell, cx| {
                                shell.portable_import_notice = None;
                                cx.notify();
                            });
                        }),
                ),
            );
            main_panel = main_panel.child(
                div()
                    .w_full()
                    .px(px(spacing::LG))
                    .py(px(spacing::MD))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.raised)
                    .text_color(theme.text)
                    .child(div().text_size(px(BODY_SIZE)).child(notice.message))
                    .child(actions),
            );
        }
        main_panel = main_panel.child(content);
        body = body.child(main_panel);
        if layout.narrow && self.ui.roster.sidebar_overlay {
            let shell = cx.entity().downgrade();
            body = body.child(sidebar_overlay(
                window,
                cx,
                &self.snapshot,
                &self.project_items,
                self.runtime_data.as_ref().map(RuntimeProjectData::project),
                self.project_home.as_ref(),
                self.project_list_loading,
                self.project_list_error,
                self.project_list_next_offset,
                self.project_command_task.is_some(),
                self.project_menu,
                self.project_notice.as_deref(),
                self.inbox_count,
                &SidebarSelection {
                    rail_index: self.rail_index,
                    keyboard_navigation_active: self.ui.roster.keyboard_navigation_active,
                    selected_index: self.selected_index,
                    hull_conversation_unread: self.hull_conversation_unread,
                    away: self.away.sidebar_selection(),
                    overlay_focus: Some((self.rail_index, self.overlay_focus_handle.clone())),
                    destination: self.destination,
                },
                &shell,
                project_switcher_header(
                    self.snapshot.project_name.as_deref().unwrap_or("Hull"),
                    &self.project_items,
                    self.runtime_data.as_ref().map(RuntimeProjectData::project),
                    SIDEBAR_WIDTH,
                    self.project_command_task.is_some(),
                    self.ui.switcher_open,
                    focus.project_switcher,
                    self.destination == AppDestination::Seats && self.selected_index.is_none(),
                    self.ui.appearance_override,
                    self.ui.increase_contrast,
                    &cx.entity().downgrade(),
                    self.switcher_menu.clone(),
                    cx,
                ),
            ));
        }
        body
    }

    fn render_routines_content(&self, cx: &gpui::App) -> gpui::AnyElement {
        if let Some(routines) = &self.routines_view {
            return div()
                .flex_1()
                .h_full()
                .child(routines.clone())
                .into_any_element();
        }
        empty_state(
            "Routines unavailable",
            "Connect Hull to view project routines.",
            cx,
        )
        .into_any_element()
    }

    fn render_project_home_content(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        project_home_view(
            &ProjectHomeViewInput {
                model: self.project_home.as_ref(),
                fallback_project_name: self.snapshot.project_name.as_deref(),
                project_id: self
                    .runtime_data
                    .as_ref()
                    .map(crate::runtime_data::RuntimeProjectData::project)
                    .or_else(|| self.project_home.as_ref().map(|home| home.project)),
            },
            &cx.entity().downgrade(),
            &self.project_home_title_focus,
            window,
            cx,
        )
    }

    fn schedule_no_project_open_folder_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.no_project_open_folder_focus_pending {
            return;
        }
        self.no_project_open_folder_focus_pending = false;

        let starting_focus = window.focused(cx);
        let destination = self.destination;
        let destination_generation = self.destination_generation;
        let open_folder_focus = self.no_project_open_folder_focus.clone();
        cx.on_next_frame(window, move |shell, window, cx| {
            if shell.snapshot.screen != AppScreen::NoProject
                || shell.destination != destination
                || shell.destination_generation != destination_generation
                || window.focused(cx) != starting_focus
            {
                return;
            }
            open_folder_focus.focus(window, cx);
        });
    }

    fn prepare_no_project_open_folder_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshot.screen != AppScreen::NoProject
            || self.selected_index.is_some()
            || (self.destination != AppDestination::ProjectHome && !self.destination.is_inbox())
        {
            return;
        }

        self.no_project_open_folder_focus = window
            .with_id(widgets::NO_PROJECT_OPEN_FOLDER_SCOPE_ID, |window| {
                window.with_id(std::any::type_name::<Button>(), |window| {
                    window.use_keyed_state(
                        widgets::NO_PROJECT_OPEN_FOLDER_BUTTON_ID,
                        cx,
                        |_, cx| cx.focus_handle().tab_stop(true),
                    )
                })
            })
            .read(cx)
            .clone();
        self.schedule_no_project_open_folder_focus(window, cx);
    }

    fn render_main_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.prepare_no_project_open_folder_focus(window, cx);
        if self.destination == AppDestination::HullConversation {
            if self.hull_conversation.is_none()
                && let Some(error) = self.runtime_startup_error.clone()
            {
                return self.render_runtime_startup_error(error, cx);
            }
            return self.hull_conversation.as_ref().map_or_else(
                || {
                    empty_state(
                        "Hull conversation unavailable",
                        "Connect Hull to open the conversation.",
                        cx,
                    )
                    .into_any_element()
                },
                |view| {
                    div()
                        .flex_1()
                        .h_full()
                        .min_h_0()
                        .child(view.clone())
                        .into_any_element()
                },
            );
        }
        if self.destination.is_inbox() {
            return self.render_inbox_main_content(cx);
        }
        if self.destination == AppDestination::AwayBriefing {
            return self.render_away_content(window, &cx.entity().downgrade(), cx);
        }
        if self.destination == AppDestination::ProjectHome
            && self.snapshot.screen != AppScreen::NoProject
        {
            return self.render_project_home_content(window, cx);
        }
        if let AppDestination::ProjectScope(scope) = self.destination {
            return project_scope_view(
                self.project_home.as_ref(),
                scope,
                &cx.entity().downgrade(),
                cx,
            );
        }
        if self.destination == AppDestination::Routines {
            return self.render_routines_content(cx);
        }
        if self.destination == AppDestination::UserModel {
            return render_user_model_content(self.user_model_view.as_ref(), cx);
        }
        if self.destination == AppDestination::Settings {
            return self.settings_view.as_ref().map_or_else(
                || {
                    empty_state(
                        "Shortcuts unavailable",
                        "Settings could not be opened. Reopen Hull to try again.",
                        cx,
                    )
                    .into_any_element()
                },
                |view| {
                    div()
                        .flex_1()
                        .h_full()
                        .child(view.clone())
                        .into_any_element()
                },
            );
        }
        if self.selected_index.is_some() {
            self.render_selected_seat_content(cx)
        } else {
            main_region(
                &self.snapshot,
                &self.ui.loading_scroll_handle,
                self.project_notice.as_deref(),
                cx,
            )
            .into_any_element()
        }
    }

    fn render_inbox_main_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.snapshot.screen == AppScreen::NoProject {
            return no_project_empty_state(self.project_notice.as_deref(), cx).into_any_element();
        }
        if let Some(inbox) = &self.inbox {
            return div()
                .flex_1()
                .h_full()
                .min_h_0()
                .child(inbox.clone())
                .into_any_element();
        }
        if let Some(error) = self.runtime_startup_error.clone() {
            return self.render_runtime_startup_error(error, cx);
        }
        div()
            .flex_1()
            .px(px(spacing::XL))
            .pt(px(spacing::XL))
            .child(page_title("Inbox"))
            .child(loading_state("Connecting to Hull…", cx))
            .child(
                div().flex().child(
                    Button::new("inbox-runtime-open-settings")
                        .label("Open Settings")
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_from_interaction(window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_runtime_startup_error(
        &self,
        error: String,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let retry_disabled = self.runtime_bootstrap_task.is_some();
        let shell = cx.entity().downgrade();
        div()
            .flex_1()
            .h_full()
            .p_6()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::SM))
            .child(error_state_with_debug_selector(
                "runtime-bootstrap-retry",
                "Hull could not start",
                retry_disabled,
                move |_, _, app| {
                    let _ = shell.update(app, super::AppShell::retry_runtime_host);
                },
                "runtime-bootstrap-retry",
                cx,
            ))
            .child(
                div()
                    .id("runtime-bootstrap-error-category")
                    .role(gpui::Role::Label)
                    .max_w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .aria_label(error.clone())
                    .child(error)
                    .test_support(),
            )
            .into_any_element()
    }

    fn render_selected_seat_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.selected_index.is_some() {
            if let (Some(view), Some(_), Some(_)) = (
                &self.seat_view,
                &self.runtime_data,
                self.selected_runtime_seat(),
            ) {
                div()
                    .flex_1()
                    .h_full()
                    .child(view.clone())
                    .into_any_element()
            } else {
                empty_state("Seat unavailable", "Select a seat from the sidebar.", cx)
                    .into_any_element()
            }
        } else {
            main_region(
                &self.snapshot,
                &self.ui.loading_scroll_handle,
                self.project_notice.as_deref(),
                cx,
            )
            .into_any_element()
        }
    }
}

fn render_user_model_content(
    view: Option<&gpui::Entity<UserModelView>>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    view.map_or_else(
        || {
            empty_state(
                "What Hull has learned unavailable",
                "Connect Hull to see what it has learned.",
                cx,
            )
            .into_any_element()
        },
        |view| {
            div()
                .flex_1()
                .h_full()
                .child(view.clone())
                .into_any_element()
        },
    )
}
