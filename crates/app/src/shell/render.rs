use super::chrome::{render_titlebar, sidebar_resize_handle};
use super::project_home_rendering::{ProjectHomeViewInput, project_home_view};
use super::widgets::{detail_header, main_region, sidebar_overlay};
use super::*;
use crate::components::{empty_state, page_column};
use crate::components::{loading_state, loading_status};
use crate::settings_view::SettingsView;
use crate::theme::ActiveHullTheme as _;
use gpui_kit::{TestSupportExt, base::ElementExt as _};

const SETTINGS_FONT_FAMILY: &str = "Inter";
const NARROW_SETTINGS_SIDEBAR_MIN_WIDTH: f32 = 760.0;
const NARROW_SETTINGS_SIDEBAR_WIDTH: f32 = 200.0;

struct RuntimeStartupToast;
struct DataResetToast;

fn same_startup_failure(left: Option<&Rc<str>>, right: Option<&Rc<str>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Rc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

impl AppShell {
    fn trace_first_usable_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "offscreen-capture")]
        if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some()
        {
            return;
        }
        if self.runtime_bootstrap_task.is_some()
            || (self.runtime_host.is_none() && self.runtime_startup_error.is_none())
            || !cx
                .try_global::<crate::startup_trace::StartupTrace>()
                .is_some_and(crate::startup_trace::StartupTrace::is_pending)
        {
            return;
        }
        let Some((started_at, span)) = cx.global_mut::<crate::startup_trace::StartupTrace>().take()
        else {
            return;
        };
        let runtime_error = self.runtime_startup_error.is_some();
        // GPUI invokes this callback after the frame containing the ready shell is rendered.
        window.on_next_frame(move |window, _| {
            crate::startup_trace::record_first_usable_frame(
                &started_at,
                &span,
                runtime_error,
                window.bounds(),
                window.is_window_active(),
            );
        });
    }
}

impl Render for AppShell {
    #[expect(
        clippy::too_many_lines,
        reason = "Keeps shell layer composition and input/focus dispatch in one ordered render pass."
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let sidebar_visible = sidebar_is_visible(narrow, self.ui.roster.sidebar_overlay);
        let sidebar_collapsed =
            !narrow && self.ui.roster.wide_sidebar_visibility == WideSidebarVisibility::Hidden;

        let fullscreen = window.is_fullscreen();
        let layout = ShellLayout {
            narrow,
            sidebar_visible,
            sidebar_collapsed,
            fullscreen,
        };

        let titlebar = render_titlebar(self, layout, window, cx);

        let body = self.render_body(layout, window, cx);
        self.trace_first_usable_frame(window, cx);
        self.sync_runtime_startup_toast(window, cx);
        if let Some(message) = self.pending_data_reset_notice.take() {
            use crate::toast_stack::{Notice, ToastWindowExt as _};

            cx.defer_in(window, move |_, window, cx| {
                window.push_toast(
                    Notice::default()
                        .id::<DataResetToast>()
                        .message(message)
                        .action(move |_, cx| {
                            crate::components::action_button(
                                "data-reset-dismiss",
                                crate::components::ActionVariant::Default,
                                crate::components::ActionSize::Default,
                            )
                            .label("Dismiss")
                            .flex_shrink_0()
                            .on_click(cx.listener(
                                |notice, _, window, cx| {
                                    notice.dismiss(window, cx);
                                },
                            ))
                        }),
                    cx,
                );
            });
        }
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .when(!theme.sidebar_material(), |root| root.bg(theme.bg))
            .child(body)
            // After the body, so its controls stay on top of content scrolled under them.
            .child(div().absolute().top_0().left_0().w_full().child(titlebar));
        if let Some(palette) = self
            .palette
            .as_ref()
            .filter(|palette| palette.read(cx).is_open())
        {
            root = root.child(palette.clone());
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
                this.open_settings(window, cx);
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::keymap::OpenCommandPalette, window, cx| {
                this.toggle_palette(window, cx);
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::keymap::OpenHull, window, cx| {
                this.open_hull_conversation(window, cx);
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::keymap::ToggleSidebar, window, cx| {
                this.toggle_roster_sidebar(window, cx);
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::keymap::SwitchProject, _, cx| {
                this.sidebar.update(cx, Sidebar::toggle_switcher);
                cx.notify();
            }),
        )
        .on_action(cx.listener(|this, _: &crate::keymap::NewWork, window, cx| {
            this.open_lead_chat(window, cx);
        }))
        .on_action(
            cx.listener(|this, _: &crate::keymap::StopTeam, window, cx| {
                if matches!(
                    this.stop_team_state(),
                    super::stop_team::StopTeamState::Ready(_)
                ) {
                    this.stop_team(window, cx);
                }
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::keymap::ToggleTeamChats, window, cx| {
                if this.active_seat_view(cx).is_some() {
                    this.toggle_team_chats(window, cx);
                }
            }),
        )
        .on_action(cx.listener(|this, _: &crate::keymap::ZoomIn, window, cx| {
            this.zoom(super::zoom::ZoomStep::In, window, cx);
        }))
        .on_action(cx.listener(|this, _: &crate::keymap::ZoomOut, window, cx| {
            this.zoom(super::zoom::ZoomStep::Out, window, cx);
        }))
        .on_action(
            cx.listener(|this, _: &crate::keymap::ResetZoom, window, cx| {
                this.zoom(super::zoom::ZoomStep::Reset, window, cx);
            }),
        )
        .on_action(cx.listener(|this, _: &super::OpenFolder, _, cx| {
            this.create_project_from_picker(cx);
        }))
        .on_action(cx.listener(
            |this, _: &crate::seat_view::OpenProviderSettings, window, cx| {
                this.open_settings(window, cx);
                if let Some(view) = &this.settings_view {
                    view.update(cx, |view, cx| {
                        view.select_page(crate::settings_view::SettingsPage::Providers, cx);
                        view.focus_page_entry(window, cx);
                    });
                }
            },
        ))
        .on_action(cx.listener(
            |this, _: &crate::seat_view::OpenSkillsSettings, window, cx| {
                this.open_settings(window, cx);
                if let Some(view) = &this.settings_view {
                    view.update(cx, |view, cx| {
                        view.select_page(crate::settings_view::SettingsPage::Skills, cx);
                        view.focus_page_entry(window, cx);
                    });
                }
            },
        ))
        .on_action(
            cx.listener(|this, _: &crate::keymap::OpenVoiceSettings, window, cx| {
                this.open_voice_settings(window, cx);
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
            if this.ui.roster.sidebar_overlay
                && !this.palette_is_open(cx)
                && !event.is_held
                && event.keystroke.key.eq_ignore_ascii_case("escape")
            {
                this.handle_roster_key_down(event, window, cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            let palette_shortcut = cx.try_global::<KeymapState>().is_some_and(|state| {
                keymap::matches_state(event, ActionId::OpenCommandPalette, state)
            });
            let new_work_shortcut = cx
                .try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, ActionId::NewWork, state));
            let team_chats_shortcut = cx.try_global::<KeymapState>().is_some_and(|state| {
                keymap::matches_state(event, ActionId::ToggleTeamChats, state)
            });
            if this.palette_is_open(cx) {
                if this.handle_palette_shortcut(event, window, cx) {
                    cx.stop_propagation();
                }
            } else if palette_shortcut
                || new_work_shortcut
                || cx
                    .try_global::<KeymapState>()
                    .is_some_and(|state| keymap::matches_state(event, ActionId::OpenHull, state))
            {
                this.handle_key_down(event, window, cx);
                cx.stop_propagation();
            } else if this.open_indexed_destination(event, window, cx)
                || (team_chats_shortcut && this.handle_named_shortcut(event, window, cx))
            {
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
    #[expect(
        clippy::too_many_lines,
        reason = "Keeps mutually exclusive top-level destination layouts in their established order."
    )]
    fn render_body(
        &mut self,
        layout: ShellLayout,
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
            // The body runs the window's full height, under the title strip. The sidebar starts
            // below the strip; the main pane reaches the top.
            .pt(px(TITLEBAR_HEIGHT))
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .font_family(if self.destination == AppDestination::Settings {
                SETTINGS_FONT_FAMILY
            } else {
                ".AppleSystemUIFont"
            })
            .on_drag_move(cx.listener(AppShell::resize_sidebar));

        // Settings uses the sidebar in wide layouts and the existing overlay in compact layouts.
        // In wide layouts it opens and closes with the same cross-fade as the main sidebar.
        let wide_settings = self.destination == AppDestination::Settings
            && layout.sidebar_visible
            && !layout.narrow;
        let split = wide_settings.then(|| {
            crate::interaction_motion::panel_progress(
                "sidebar-split",
                !layout.sidebar_collapsed,
                window,
                cx,
            )
        });
        let settings_sidebar = self.destination == AppDestination::Settings
            && layout.sidebar_visible
            && split.map_or(!layout.sidebar_collapsed, |progress| progress > 0.)
            && (!layout.narrow
                || window.bounds().size.width >= px(NARROW_SETTINGS_SIDEBAR_MIN_WIDTH));
        if settings_sidebar && let Some(settings) = self.settings_view.clone() {
            let width = if layout.narrow {
                NARROW_SETTINGS_SIDEBAR_WIDTH
            } else {
                self.sidebar.read(cx).width()
            };
            let panel =
                settings.update(cx, |view, cx| view.render_sidebar(width, layout.narrow, cx));
            let panel = match split.filter(|progress| *progress < 1.) {
                Some(progress) => {
                    let rail = self
                        .sidebar
                        .update(cx, |sidebar, cx| sidebar.compact_rail_underlay(window, cx));
                    crate::sidebar::sidebar_transition(
                        width,
                        progress,
                        panel.into_any_element(),
                        rail,
                        cx,
                    )
                }
                None => panel.into_any_element(),
            };
            body = body.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .track_focus(&self.sidebar_region_focus)
                    .tab_stop(false)
                    .child(panel)
                    // The title strip paints only the wide sidebar's edge.
                    .when(layout.narrow, |sidebar| {
                        sidebar.child(crate::components::titlebar_divider(cx).right_0())
                    }),
            );
        } else if layout.sidebar_visible {
            if layout.narrow || layout.sidebar_collapsed {
                body = body.child(self.sidebar.clone());
            } else {
                body = body.child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .track_focus(&self.sidebar_region_focus)
                        .tab_stop(false)
                        .child(self.sidebar.clone())
                        .when(!layout.sidebar_collapsed, |sidebar| {
                            sidebar.child(sidebar_resize_handle(
                                &self.sidebar_resize_focus,
                                window,
                                cx,
                            ))
                        }),
                );
            }
        } else if layout.narrow {
            body = body.child(
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.compact_rail_underlay(window, cx)),
            );
        }

        let content = self.render_main_content(window, cx);
        let mut main_panel = div()
            .debug_selector(|| "shell-main-content".to_owned())
            .relative()
            .mt(px(-TITLEBAR_HEIGHT))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(theme.bg)
            .flex()
            .flex_col()
            .track_focus(&self.main_content_focus)
            .tab_group()
            .tab_stop(false);
        #[cfg(target_os = "macos")]
        {
            main_panel = main_panel.child(crate::composer_pill::control_glass::backdrop(theme.bg));
        }
        let mut content_panel = div().flex_1().min_h_0().min_w_0().flex().flex_col();
        for (id, failure) in [
            ("last-screen-read-error", &self.destination_read_error),
            ("last-screen-restore-error", &self.destination_restore_error),
        ] {
            if let Some(message) = failure {
                content_panel = content_panel.child(
                    crate::components::muted_note(message.clone(), cx)
                        .id(id)
                        .role(gpui::Role::Status)
                        .aria_label(message.clone())
                        .text_color(theme.status_error)
                        .px(px(spacing::LG))
                        .test_support(),
                );
            }
        }
        if let Some(failure) = self.destination_write_failed.clone() {
            let retry_disabled = self
                .destination_writer
                .as_ref()
                .is_none_or(tokio::sync::watch::Sender::is_closed)
                || self.current_saved_destination().is_none();
            content_panel = content_panel.child(
                crate::components::error_row(
                    div()
                        .id("last-screen-write-error")
                        .role(gpui::Role::Status)
                        .aria_label(super::destination_persistence::WRITE_ERROR)
                        .text_color(theme.status_error)
                        .child(super::destination_persistence::WRITE_ERROR)
                        .test_support(),
                    crate::components::action_button(
                        "retry-last-screen-write",
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Small,
                    )
                    .label("Retry")
                    .accessibility_label("Retry saving last screen")
                    .disabled(retry_disabled)
                    .on_click(cx.listener(move |shell, _, _, _| {
                        if shell
                            .destination_write_failed
                            .as_ref()
                            .is_some_and(|current| std::sync::Arc::ptr_eq(current, &failure))
                            && shell
                                .destination_write_status
                                .as_ref()
                                .is_some_and(|status| {
                                    status.borrow().as_ref().is_some_and(|current| {
                                        std::sync::Arc::ptr_eq(current, &failure)
                                    })
                                })
                        {
                            shell.persist_current_destination();
                        }
                    })),
                )
                .w_full()
                .px(px(spacing::LG))
                .py(px(spacing::SM)),
            );
        }
        let mut notices = self.new_work_notice.iter().cloned().collect::<Vec<_>>();
        if self.destination_restore_overridden
            && !self.destination_restore_finished
            && self.destination_writer.is_none()
        {
            notices.push(super::destination_persistence::UNSAVED_DURING_STARTUP.to_owned());
        }
        if !notices.is_empty() {
            let message = notices.join("\n");
            content_panel = content_panel.child(
                crate::components::muted_note(message.clone(), cx)
                    .id("new-work-notice")
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .px(px(spacing::LG))
                    .test_support(),
            );
        }
        if self.destination == AppDestination::Seats
            && self.runtime_data.is_none()
            && let Some(seat) = self
                .selected_index
                .and_then(|index| self.snapshot.seats.get(index))
        {
            let pod = seat.pod.as_ref().map(|pod| pod.name.clone());
            content_panel = content_panel.child(detail_header(
                seat,
                pod,
                DetailLayout {
                    name_limit: if window.bounds().size.width < px(1_100.) {
                        18
                    } else {
                        32
                    },
                    rail_mode: false,
                    sidebar_visible: true,
                },
                layout.fullscreen,
                cx,
            ));
        }
        // Views that scroll to the window's top edge leave room for the title strip themselves.
        let under_strip = match self.destination {
            AppDestination::ProjectHome
            | AppDestination::AwayBriefing
            | AppDestination::Routines
            | AppDestination::Settings => true,
            AppDestination::Seats => {
                self.active_seat_view(cx).is_none()
                    && (self.runtime_data.is_some() || self.selected_index.is_none())
            }
            AppDestination::HullConversation => self
                .hull_conversation
                .as_ref()
                .is_some_and(|view| view.read(cx).reaches_window_top(cx)),
            _ => self.destination.is_inbox(),
        };
        let has_notice = self.destination_read_error.is_some()
            || self.destination_restore_error.is_some()
            || self.destination_write_failed.is_some()
            || !notices.is_empty();
        if !under_strip || has_notice {
            content_panel = content_panel.pt(px(TITLEBAR_HEIGHT));
        }
        content_panel = content_panel.child(content);
        let toasts = crate::toast_stack::ToastLayer::overlay(window, cx);
        // What floats over the content, and what places itself inside the content region, sits
        // below the title strip.
        let mut region = div()
            .absolute()
            .top(px(TITLEBAR_HEIGHT))
            .bottom_0()
            .left_0()
            .right_0()
            .on_prepaint(crate::content_region::ContentRegion::set);
        // The sidebar's Away switch shows the mode; Settings replaces that sidebar, so there the
        // badge floats over the content so toggling it never moves what is underneath. A toast
        // takes the same place.
        let away_on = self.away.read(cx).is_away();
        if self.destination == AppDestination::Settings
            && (away_on || self.away_badge_leaving.is_some())
            && toasts.is_none()
        {
            // Deferred, so it paints after the deferred header actions it can overlap; native glass
            // under those controls would otherwise show through the badge. Menus keep a higher priority.
            region = region.child(gpui::deferred(
                div()
                    .absolute()
                    .top(px(spacing::XS))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(crate::away::status_badge(!away_on, cx)),
            ));
        }
        main_panel = main_panel
            .child(content_panel)
            .child(region.children(toasts));
        body = body.child(main_panel);
        if layout.narrow && self.ui.roster.sidebar_overlay {
            let sidebar = if self.destination == AppDestination::Settings {
                self.settings_view
                    .as_ref()
                    .map(|settings| {
                        settings.update(cx, |view, cx| {
                            view.render_sidebar(NARROW_SETTINGS_SIDEBAR_WIDTH, true, cx)
                        })
                    })
                    .unwrap_or_else(|| self.sidebar.clone().into_any_element())
            } else {
                self.sidebar.clone().into_any_element()
            };
            body = body.child(sidebar_overlay(
                sidebar,
                &self.overlay_focus_handle,
                &cx.entity().downgrade(),
                cx,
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
        page_column(
            None,
            empty_state(
                gpui_kit::assets::IconName::CalendarClock,
                "Routines unavailable",
                "Connect Hull to view project routines.",
                cx,
            ),
        )
        .into_any_element()
    }

    fn render_project_home_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let view = self.project_home_view.read(cx);
        let (scroll, title_focus) = (view.scroll.clone(), view.title_focus.clone());
        let row_focus = view.row_focus().clone();
        let missions = view.missions.clone();
        project_home_view(
            &ProjectHomeViewInput {
                model: self.project_home.as_ref(),
                fallback_project_name: self.snapshot.project_name.as_deref(),
                completed_results: self.completed_results.as_ref(),
                lead_read_failure: self
                    .lead_read_failure
                    .as_ref()
                    .filter(|failure| failure.is_current(self)),
                lead_read_busy: self.lead_read_retry_task.is_some()
                    || self.project_home_task.is_some(),
                scroll: &scroll,
                view: self.project_home_view.downgrade(),
                row_focus: &row_focus,
                missions: &missions,
                stop_team: self.stop_team_state(),
                project_id: self
                    .runtime_data
                    .as_ref()
                    .map(crate::runtime_data::RuntimeProjectData::project)
                    .or_else(|| self.project_home.as_ref().map(|home| home.project)),
            },
            &cx.entity().downgrade(),
            &title_focus,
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
        let open_folder_focus = self.no_project_open_folder_focus.clone();
        cx.on_next_frame(window, move |shell, window, cx| {
            if shell.snapshot.project_name.is_some()
                || shell.destination != destination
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
        if self.snapshot.project_name.is_some()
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
            if let Some(view) = &self.hull_conversation {
                let sidebar = self.sidebar.read(cx);
                let no_projects = sidebar.has_no_projects();
                let project_count = sidebar.loaded_project_count();
                view.update(cx, |view, cx| {
                    view.set_open_folder_prompt(no_projects, project_count, cx)
                });
            }
            let content = if let Some(view) = &self.hull_conversation {
                view.clone().into_any_element()
            } else {
                self.render_startup_welcome(window, cx)
            };
            return div()
                .flex_1()
                .h_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(content)
                .into_any_element();
        }
        if self.destination.is_inbox() {
            return self.render_inbox_main_content(cx);
        }
        if self.destination == AppDestination::AwayBriefing {
            return div()
                .flex_1()
                .h_full()
                .child(self.away.clone())
                .into_any_element();
        }
        if self.destination == AppDestination::ProjectHome
            && let Some(results) = self.completed_results.clone()
            && let Some(page) = super::project_completed_work_rendering::result_page(
                &results,
                self.project_home.as_ref(),
                window,
                cx,
            )
        {
            return page;
        }
        if self.destination == AppDestination::ProjectHome && self.snapshot.project_name.is_some() {
            return self.render_project_home_content(window, cx);
        }
        if self.destination == AppDestination::Routines {
            return self.render_routines_content(cx);
        }
        if self.destination == AppDestination::Settings {
            return self.settings_view.as_ref().map_or_else(
                || {
                    page_column(
                        None,
                        empty_state(
                            gpui_kit::assets::IconName::Keyboard,
                            "Shortcuts unavailable",
                            "Settings could not be opened. Reopen Hull to try again.",
                            cx,
                        ),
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
                self.project_notice
                    .as_deref()
                    .filter(|_| self.rename_project.is_none()),
                (
                    self.runtime_data.as_ref().map(|data| data.project()),
                    &self.roster_retry_focus,
                ),
                cx,
            )
            .into_any_element()
        }
    }

    fn render_startup_welcome(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::composer_pill::{ComposerGlow, ComposerRecoveryNotice, ComposerStatus};
        use crate::seat_view::welcome::{welcome_column, welcome_scroll};
        let composer = &self.startup_composer;
        let failure = self
            .runtime_startup_error
            .clone()
            .filter(|_| self.runtime_bootstrap_task.is_none());
        if !same_startup_failure(failure.as_ref(), self.startup_composer_failure.as_ref())
            || !self.startup_composer_synced
        {
            self.startup_composer_failure = failure.clone();
            self.startup_composer_synced = true;
            let retry_allowed = self.startup_retry_allowed;
            composer.update(cx, |composer, cx| {
                composer.set_status(
                    ComposerStatus {
                        input_label: "Message Hull".into(),
                        show_open_folder: true,
                        glow: ComposerGlow::Hull,
                        editor_disabled: true,
                        host_unavailable: true,
                        send_disabled_reason: Some("Hull is not connected".into()),
                        recovery_notice: failure.map(|failure| ComposerRecoveryNotice {
                            identity: Rc::new(()),
                            message: failure.to_string(),
                            card: (
                                "Retry starting Hull".to_owned(),
                                "Hull couldn’t start. Try again.".to_owned(),
                            ),
                            action_label: if retry_allowed { "Retry" } else { "" }.to_owned(),
                            actions: if retry_allowed {
                                vec!["Retry starting Hull".to_owned()]
                            } else {
                                vec![]
                            },
                            busy: false,
                            inline: true,
                            welcome: retry_allowed,
                        }),
                        ..ComposerStatus::default()
                    },
                    cx,
                );
            });
        }
        let composer = composer.clone();
        let compact_height = crate::toast_stack::compact_shelf_viewport_height(window, cx);
        let content = welcome_column(true, compact_height.is_some(), cx)
            .child(composer)
            .when(self.runtime_bootstrap_task.is_some(), |column| {
                column.child(
                    loading_state("Starting Hull…", cx)
                        .id("hull-runtime-starting")
                        .role(gpui::Role::Status)
                        .aria_label("Starting Hull")
                        .test_support(),
                )
            });
        welcome_scroll(
            content,
            &self.startup_welcome_scroll,
            compact_height,
            window,
            cx,
        )
        .into_any_element()
    }

    fn render_inbox_main_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let failure = self
            .runtime_startup_error
            .clone()
            .filter(|_| self.runtime_bootstrap_task.is_none());
        if let Some(inbox) = &self.inbox {
            return div()
                .flex_1()
                .h_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(inbox.clone())
                .into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .id("inbox-runtime-shell")
            .overflow_y_scroll()
            .child(crate::decisions_view::presentation::unavailable_inbox_header(cx))
            .child(
                div()
                    .debug_selector(|| "inbox-runtime-content".into())
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .when(failure.is_none(), |content| {
                        content.child(loading_status(
                            "inbox-runtime-connecting",
                            "Connecting to Hull…",
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .gap(px(spacing::XS))
                            .when_some(
                                failure.clone().filter(|_| self.startup_retry_allowed),
                                |row, failure| {
                                    row.child(
                                        crate::components::action_button(
                                            "inbox-runtime-retry",
                                            crate::components::ActionVariant::Primary,
                                            crate::components::ActionSize::Small,
                                        )
                                        .label("Retry starting Hull")
                                        .on_click(
                                            cx.listener(move |shell, _, window, cx| {
                                                shell.retry_startup_failure(&failure, window, cx);
                                            }),
                                        ),
                                    )
                                },
                            )
                            .child(
                                crate::components::action_button(
                                    "inbox-runtime-open-settings",
                                    crate::components::ActionVariant::Default,
                                    crate::components::ActionSize::Small,
                                )
                                .label("Open Settings")
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.open_settings(window, cx);
                                    },
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn startup_toast_failure(&self) -> Option<Rc<str>> {
        if self.destination == AppDestination::Settings || self.runtime_bootstrap_task.is_some() {
            return None;
        }
        let failure = self.runtime_startup_error.as_ref()?;
        if self
            .runtime_startup_toast_dismissed
            .as_ref()
            .is_some_and(|dismissed| Rc::ptr_eq(dismissed, failure))
        {
            return None;
        }
        Some(failure.clone())
    }

    fn sync_runtime_startup_toast(&self, window: &Window, cx: &mut Context<Self>) {
        use crate::toast_stack::{Notice, ToastWindowExt as _};

        let current = self.startup_toast_failure();
        if same_startup_failure(
            current.as_ref(),
            self.runtime_startup_toast_failure.as_ref(),
        ) {
            return;
        }
        cx.defer_in(window, |shell, window, cx| {
            let current = shell.startup_toast_failure();
            if same_startup_failure(
                current.as_ref(),
                shell.runtime_startup_toast_failure.as_ref(),
            ) {
                return;
            }
            shell.runtime_startup_toast_failure = current.clone();
            let Some(failure) = current else {
                window.remove_toast::<RuntimeStartupToast>(cx);
                return;
            };
            let retry_allowed = shell.startup_retry_allowed;
            let retry_view = cx.weak_entity();
            let retry_failure = failure.clone();
            let details_view = cx.weak_entity();
            let details_failure = failure.clone();
            let notice = Notice::error()
                .id::<RuntimeStartupToast>()
                .message(if retry_allowed {
                    "Couldn’t start agents.".to_owned()
                } else {
                    failure.to_string()
                });
            let notice = if retry_allowed {
                notice.action(move |_, _| {
                    let weak = retry_view.clone();
                    let failure = retry_failure.clone();
                    crate::components::toast_retry("runtime-bootstrap-retry").on_click(
                        move |_, window, cx| {
                            // The failure may have changed since this action was painted.
                            drop(weak.update(cx, |shell, cx| {
                                if same_startup_failure(
                                    shell.runtime_startup_toast_failure.as_ref(),
                                    Some(&failure),
                                ) {
                                    shell.retry_startup_failure(&failure, window, cx);
                                }
                            }));
                        },
                    )
                })
            } else {
                notice
            };
            window.push_toast(
                notice
                    .with_dismiss("runtime-bootstrap-dismiss")
                    .on_dismiss(move |window, cx| {
                        drop(details_view.update(cx, |shell, cx| {
                            shell.dismiss_startup_notice(&details_failure, window, cx);
                        }));
                    }),
                cx,
            );
        });
    }

    fn dismiss_startup_notice(
        &mut self,
        failure: &Rc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::toast_stack::ToastWindowExt as _;

        if self.runtime_bootstrap_task.is_some()
            || !same_startup_failure(self.runtime_startup_error.as_ref(), Some(failure))
            || !same_startup_failure(self.runtime_startup_toast_failure.as_ref(), Some(failure))
        {
            return false;
        }
        window.remove_toast::<RuntimeStartupToast>(cx);
        self.runtime_startup_toast_failure = None;
        self.runtime_startup_toast_dismissed = Some(failure.clone());
        cx.notify();
        true
    }

    pub(super) fn retry_startup_failure(
        &mut self,
        failure: &Rc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;

        if self.startup_retry_allowed
            && self.destination != AppDestination::Settings
            && self.runtime_bootstrap_task.is_none()
            && self
                .runtime_startup_error
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, failure))
        {
            if window.last_input_was_keyboard() {
                self.sidebar_toggle_focus.focus(window, cx);
            }
            window.remove_toast::<RuntimeStartupToast>(cx);
            self.runtime_startup_toast_failure = None;
            self.runtime_startup_toast_dismissed = None;
            self.retry_runtime_host(cx);
        }
    }

    fn render_selected_seat_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.selected_index.is_some() {
            if let Some(view) = self.active_seat_view(cx) {
                div()
                    .flex_1()
                    .h_full()
                    .child(view.clone())
                    .into_any_element()
            } else {
                page_column(
                    None,
                    empty_state(
                        gpui_kit::assets::IconName::User,
                        "Seat unavailable",
                        "This seat isn’t available right now. Select another seat from the sidebar.",
                        cx,
                    )
                    .debug_selector(|| "seat-unavailable".into()),
                )
                .into_any_element()
            }
        } else {
            main_region(
                &self.snapshot,
                &self.ui.loading_scroll_handle,
                self.project_notice
                    .as_deref()
                    .filter(|_| self.rename_project.is_none()),
                (
                    self.runtime_data.as_ref().map(|data| data.project()),
                    &self.roster_retry_focus,
                ),
                cx,
            )
            .into_any_element()
        }
    }
}
