use super::chrome::{render_titlebar, sidebar_resize_handle};
use super::project_home_rendering::{ProjectHomeViewInput, project_home_view, project_scope_view};
use super::widgets::{detail_header, empty_state, main_region, sidebar_overlay};
use super::*;
use crate::components::{loading_state, loading_status};
use crate::settings_view::SettingsView;
use crate::theme::ActiveHullTheme as _;
use gpui::App;
use gpui_kit::{TestSupportExt, base::ElementExt as _};

const STARTUP_DETAILS_WIDTH: f32 = 382.0;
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

fn startup_details_band(
    anchor: gpui::Bounds<gpui::Pixels>,
    window: &Window,
    cx: &App,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let root = window.root::<gpui_kit::base::Root>().flatten()?;
    let root = root.read(cx);
    gpui_kit::base::available_panel_above(
        root.content_bounds()?.inset(px(spacing::MD)),
        anchor,
        root.actionable_bounds(),
        (px(STARTUP_DETAILS_WIDTH), px(300.)),
        (px(spacing::SM), px(90.)),
    )
}

fn startup_details_disclosure(
    trigger: Button,
    failure: &Rc<str>,
    placement: (
        Option<gpui::Bounds<gpui::Pixels>>,
        Option<gpui::Bounds<gpui::Pixels>>,
    ),
    open_guard: impl Fn(&Window, &App) -> bool + 'static,
    dismiss_view: Option<gpui::WeakEntity<AppShell>>,
) -> gpui::AnyElement {
    let (bounds, band) = placement;
    let key = Rc::as_ptr(failure).cast::<()>() as usize;
    // Startup errors are issue-based recovery copy; keep backup names out of the disclosure.
    let guidance = failure
        .split(" Previous data was saved as ")
        .next()
        .unwrap_or_default()
        .to_owned();
    let detail_failure = failure.clone();
    gpui_kit::base::Popover::new(("startup-details", key))
        .anchor(gpui::Anchor::BottomCenter)
        .offset(px(spacing::SM))
        .constrain_height(true)
        .minimum_chrome_height(px(2. * crate::theme::CONTROL_HEIGHT
            + 2. * spacing::MD
            + spacing::XS))
        .when_some(bounds, gpui_kit::base::Popover::positioning_bounds)
        .trigger(trigger)
        .open_guard(open_guard)
        .when_some(bounds.zip(band), |popover, (anchor, band)| {
            popover.horizontal_offset(band.center().x - anchor.center().x)
        })
        .when(bounds.is_some() && band.is_none(), |popover| {
            let guidance = guidance.clone();
            let dismiss_view = dismiss_view.clone();
            let failure = failure.clone();
            popover.open_fallback(move |window, cx| {
                use gpui_component::WindowExt as _;
                if !window.has_active_dialog(cx) {
                    let guidance = guidance.clone();
                    let dismiss_view = dismiss_view.clone();
                    let failure = failure.clone();
                    window.open_dialog(cx, move |dialog, _, _| {
                        let dismiss_view = dismiss_view.clone();
                        let failure = failure.clone();
                        dialog
                            .title("Startup details")
                            .width(px(STARTUP_DETAILS_WIDTH))
                            .child(guidance.clone())
                            .when_some(dismiss_view, |dialog, view| {
                                dialog.child(
                                    crate::components::action_button(
                                        "startup-details-dismiss-notice",
                                        crate::components::ActionVariant::Outline,
                                        crate::components::ActionSize::Default,
                                    )
                                    .label("Dismiss notice")
                                    .on_click(
                                        move |_, window, cx| {
                                            if view
                                                .update(cx, |shell, cx| {
                                                    shell.dismiss_startup_notice(
                                                        &failure, window, cx,
                                                    )
                                                })
                                                .unwrap_or(false)
                                            {
                                                window.close_dialog(cx);
                                                if window.last_input_was_keyboard() {
                                                    drop(view.update(cx, |shell, cx| {
                                                        shell
                                                            .sidebar_toggle_focus
                                                            .focus(window, cx);
                                                    }));
                                                }
                                            }
                                        },
                                    ),
                                )
                            })
                    });
                }
            })
        })
        .content(move |_, _, cx| {
            let theme = cx.hull_theme();
            let popover = cx.weak_entity();
            crate::components::outlined_surface(div(), theme)
                .id("startup-details-disclosure")
                .debug_selector(|| "startup-details-disclosure".to_owned())
                .w(band.map_or(px(STARTUP_DETAILS_WIDTH), |band| band.size.width))
                .max_w_full()
                .min_h_0()
                .max_h_full()
                .when_some(band, |panel, band| panel.max_h(band.size.height))
                .rounded(px(crate::theme::MENU_RADIUS))
                .bg(theme.bg)
                .p(px(spacing::MD))
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(BODY_SIZE))
                                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Startup details"),
                        )
                        .child(
                            crate::components::action_button(
                                "startup-details-close",
                                crate::components::ActionVariant::IconSquare,
                                crate::components::ActionSize::Default,
                            )
                            .icon(gpui_kit::assets::IconName::X)
                            .accessibility_label("Close")
                            .tooltip("Close")
                            .on_click(move |_, window, cx| {
                                popover
                                    .update(cx, |state, cx| state.dismiss(window, cx))
                                    .ok();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("runtime-bootstrap-error-detail")
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_size(px(BODY_SIZE))
                        .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                        .text_color(theme.text_muted)
                        .role(gpui::Role::Label)
                        .aria_label(guidance.clone())
                        .child(guidance.clone())
                        .test_support(),
                )
                .when_some(dismiss_view.clone(), |panel, view| {
                    let failure = detail_failure.clone();
                    let popover = cx.weak_entity();
                    panel.child(
                        crate::components::action_button(
                            "startup-details-dismiss-notice",
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .label("Dismiss notice")
                        .on_click(move |_, window, cx| {
                            if view
                                .update(cx, |shell, cx| {
                                    shell.dismiss_startup_notice(&failure, window, cx)
                                })
                                .unwrap_or(false)
                            {
                                drop(popover.update(cx, |state, cx| state.dismiss(window, cx)));
                                if window.last_input_was_keyboard() {
                                    drop(view.update(cx, |shell, cx| {
                                        shell.sidebar_toggle_focus.focus(window, cx);
                                    }));
                                }
                            }
                        }),
                    )
                })
        })
        .into_any_element()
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

        self.initialize_inbox(window, cx);
        if self.destination == AppDestination::HullConversation
            && self.hull_conversation.is_none()
            && self.runtime_host.is_some()
        {
            self.open_hull_conversation(window, cx);
        }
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
                                crate::components::ActionVariant::Outline,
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
            .when(!crate::sidebar_material_enabled(), |root| root.bg(theme.bg))
            .child(titlebar)
            .child(body);
        if let Some(palette) = self
            .palette
            .as_ref()
            .filter(|palette| palette.read(cx).is_open())
        {
            root = root.child(palette.clone());
        }
        #[cfg(target_os = "macos")]
        if crate::sidebar_material_enabled() {
            root = root.relative().child(crate::glass_panes::commit(theme.bg));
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
            if this.palette_is_open(cx) {
                if this.handle_palette_shortcut(event, window, cx) {
                    cx.stop_propagation();
                }
            } else if palette_shortcut || new_work_shortcut {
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
            .when(!crate::sidebar_material_enabled(), |body| body.bg(theme.bg))
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .font_family(if self.destination == AppDestination::Settings {
                SETTINGS_FONT_FAMILY
            } else {
                ".AppleSystemUIFont"
            })
            .on_drag_move(cx.listener(AppShell::resize_sidebar));

        // Settings uses the sidebar in wide layouts and the existing overlay in compact layouts.
        let settings_sidebar = self.destination == AppDestination::Settings
            && layout.sidebar_visible
            && !layout.sidebar_collapsed
            && (!layout.narrow
                || window.bounds().size.width >= px(NARROW_SETTINGS_SIDEBAR_MIN_WIDTH));
        if settings_sidebar && let Some(settings) = self.settings_view.clone() {
            let width = if layout.narrow {
                NARROW_SETTINGS_SIDEBAR_WIDTH
            } else {
                self.sidebar.read(cx).width()
            };
            body = body.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .track_focus(&self.sidebar_region_focus)
                    .tab_stop(false)
                    .child(
                        settings
                            .update(cx, |view, cx| view.render_sidebar(width, layout.narrow, cx)),
                    ),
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
                            sidebar.child(sidebar_resize_handle(cx))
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
        let conversation_hosts_notices = match self.destination {
            AppDestination::HullConversation => self.hull_conversation.is_some(),
            AppDestination::Seats => self.active_seat_view(cx).is_some(),
            _ => false,
        };
        let mut main_panel = div()
            .debug_selector(|| "shell-main-content".to_owned())
            .relative()
            .on_prepaint(|bounds, window, cx| {
                if let Some(root) = window.root::<gpui_kit::base::Root>().flatten() {
                    root.update(cx, |root, cx| {
                        root.set_content_bounds(bounds, cx);
                        root.begin_content_obstruction();
                    });
                }
            })
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .bg(theme.bg)
            .flex()
            .flex_col()
            .track_focus(&self.main_content_focus)
            .tab_group()
            .tab_stop(false);
        for (id, failure) in [
            ("last-screen-read-error", &self.destination_read_error),
            ("last-screen-restore-error", &self.destination_restore_error),
        ] {
            if let Some(message) = failure {
                main_panel = main_panel.child(
                    crate::components::empty_state_note(message.clone(), cx)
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
            main_panel = main_panel.child(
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
                        crate::components::ActionVariant::Outline,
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
            main_panel = main_panel.child(
                crate::components::empty_state_note(message.clone(), cx)
                    .id("new-work-notice")
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .px(px(spacing::LG))
                    .test_support(),
            );
        }
        if let Some(notice) = &self.portable_import_notice {
            let message = notice.message.clone();
            let dismiss = cx.entity().downgrade();
            let choose_folder = dismiss.clone();
            let choose_notice = notice.clone();
            let dismiss_notice = notice.clone();
            let mut actions = div().flex().flex_wrap().items_center().gap(px(spacing::SM));
            if notice.choose_folder {
                actions = actions.child(
                    crate::components::action_button(
                        "portable-import-choose-folder",
                        crate::components::ActionVariant::Primary,
                        crate::components::ActionSize::Default,
                    )
                    .label("Choose another folder")
                    .on_click(move |_, _, cx| {
                        choose_folder
                            .update(cx, |shell, cx| {
                                if shell
                                    .portable_import_notice
                                    .as_ref()
                                    .is_some_and(|current| Rc::ptr_eq(current, &choose_notice))
                                {
                                    shell.portable_import_notice = None;
                                    shell.create_project_from_picker(cx);
                                }
                            })
                            .ok();
                    }),
                );
            }
            actions = actions.child(
                div().flex_1().flex().justify_end().child(
                    crate::components::action_button(
                        "portable-import-dismiss",
                        crate::components::ActionVariant::Outline,
                        crate::components::ActionSize::Default,
                    )
                    .label("Dismiss")
                    .on_click(move |_, _, cx| {
                        dismiss
                            .update(cx, |shell, cx| {
                                if shell
                                    .portable_import_notice
                                    .as_ref()
                                    .is_some_and(|current| Rc::ptr_eq(current, &dismiss_notice))
                                {
                                    shell.portable_import_notice = None;
                                    cx.notify();
                                }
                            })
                            .ok();
                    }),
                ),
            );
            main_panel = main_panel.child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(spacing::LG))
                    .py(px(spacing::SM))
                    .flex()
                    .justify_center()
                    .child(
                        crate::components::raised_surface(theme)
                            .w_full()
                            .max_w(px(crate::components::CHAT_COLUMN_MAX_WIDTH))
                            .p(px(spacing::MD))
                            .flex()
                            .flex_col()
                            .gap(px(spacing::SM))
                            .text_color(theme.text)
                            .child(div().text_size(px(BODY_SIZE)).child(message))
                            .child(actions),
                    ),
            );
        }
        if self.destination == AppDestination::Seats
            && self.runtime_data.is_none()
            && let Some(seat) = self
                .selected_index
                .and_then(|index| self.snapshot.seats.get(index))
        {
            let pod = match &seat.pod {
                Ok(Some(pod)) => crate::view_model::pod_labels(&self.snapshot.seats)
                    .get(pod)
                    .cloned(),
                _ => None,
            };
            main_panel = main_panel.child(detail_header(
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
        if self.destination != AppDestination::HullConversation && self.away.read(cx).is_away() {
            main_panel = main_panel.child(
                div()
                    .w_full()
                    .px(px(spacing::MD))
                    .pt(px(spacing::MD))
                    .child(crate::away::status_badge(cx)),
            );
        }
        main_panel = main_panel
            .child(content)
            .on_prepaint(|_, window, cx| {
                if let Some(root) = window.root::<gpui_kit::base::Root>().flatten() {
                    root.update(cx, |root, cx| root.finish_content_obstruction(cx));
                }
            })
            .when(!conversation_hosts_notices, |panel| {
                panel.children(crate::toast_stack::ToastLayer::overlay(window, cx))
            });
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
                completed_results: self.completed_results.as_ref(),
                lead_read_failure: self
                    .lead_read_failure
                    .as_ref()
                    .filter(|failure| failure.is_current(self)),
                lead_read_busy: self.lead_read_retry_task.is_some()
                    || self.project_home_task.is_some(),
                scroll: &self.project_home_scroll,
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
                .when_some(
                    self.runtime_startup_error
                        .clone()
                        .filter(|_| self.runtime_bootstrap_task.is_none()),
                    |content, error| {
                        content.child(self.render_runtime_startup_details(error, window, cx))
                    },
                )
                .into_any_element();
        }
        if self.destination.is_inbox() {
            return self.render_inbox_main_content(window, cx);
        }
        if self.destination == AppDestination::AwayBriefing {
            return div()
                .flex_1()
                .h_full()
                .child(self.away.clone())
                .into_any_element();
        }
        if self.destination == AppDestination::ProjectHome && self.snapshot.project_name.is_some() {
            return self.render_project_home_content(window, cx);
        }
        if let AppDestination::ProjectScope(scope) = self.destination {
            return project_scope_view(
                self.project_home.as_ref(),
                scope,
                &cx.entity().downgrade(),
                window,
                cx,
            );
        }
        if self.destination == AppDestination::Routines {
            return self.render_routines_content(cx);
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
        use crate::composer_pill::{Composer, ComposerGlow, ComposerStatus};
        use crate::seat_view::welcome::{welcome_column, welcome_scroll};
        let composer = self.startup_composer.get_or_insert_with(|| {
            let editor = cx.new(|cx| {
                gpui_component::input::TextareaState::new(window, cx).placeholder("Message Hull…")
            });
            cx.new(|cx| {
                let mut composer =
                    Composer::new(crate::seat_view::composer_config(false), editor, None, cx);
                composer.set_status(
                    ComposerStatus {
                        input_label: "Message Hull".into(),
                        show_open_folder: true,
                        glow: ComposerGlow::Hull,
                        editor_disabled: true,
                        host_unavailable: true,
                        send_disabled_reason: Some("Hull is not connected".into()),
                        ..ComposerStatus::default()
                    },
                    cx,
                );
                composer
            })
        });
        let compact_height = crate::toast_stack::compact_shelf_viewport_height(window, cx);
        let content = welcome_column(true, false, compact_height.is_some(), cx)
            .child(composer.clone())
            .when(self.runtime_bootstrap_task.is_some(), |column| {
                column.child(
                    loading_state("Starting Hull…", cx)
                        .id("hull-runtime-starting")
                        .role(gpui::Role::Status)
                        .aria_label("Starting Hull")
                        .test_support(),
                )
            });
        welcome_scroll(content, &self.startup_welcome_scroll, compact_height).into_any_element()
    }

    fn render_inbox_main_content(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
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
                .when_some(failure, |content, error| {
                    content.child(self.render_runtime_startup_details(error, window, cx))
                })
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
                        div().flex().child(
                            crate::components::action_button(
                                "inbox-runtime-open-settings",
                                crate::components::ActionVariant::Outline,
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
            .when_some(failure, |content, error| {
                content.child(self.render_runtime_startup_details(error, window, cx))
            })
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
            let retry_view = cx.weak_entity();
            let retry_failure = failure.clone();
            let details_view = cx.weak_entity();
            let details_failure = failure.clone();
            window.push_toast(
                Notice::error()
                    .id::<RuntimeStartupToast>()
                    .message("Couldn’t start agents.")
                    .persistent()
                    .action(move |_, _| {
                        let weak = retry_view.clone();
                        let failure = retry_failure.clone();
                        crate::theme::toast_retry("runtime-bootstrap-retry").on_click(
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
                    .secondary_action(move |bounds, window, cx| {
                        let rendered_destination = details_view
                            .upgrade()
                            .map(|shell| shell.read(cx).destination);
                        let view = details_view.clone();
                        let failure = details_failure.clone();
                        let current = move |_: &Window, cx: &App| {
                            view.upgrade().is_some_and(|shell| {
                                let shell = shell.read(cx);
                                Some(shell.destination) == rendered_destination
                                    && shell.destination != AppDestination::Settings
                                    && shell.runtime_bootstrap_task.is_none()
                                    && same_startup_failure(
                                        shell.runtime_startup_error.as_ref(),
                                        Some(&failure),
                                    )
                                    && same_startup_failure(
                                        shell.runtime_startup_toast_failure.as_ref(),
                                        Some(&failure),
                                    )
                            })
                        };
                        let trigger = crate::components::action_button(
                            "runtime-bootstrap-details",
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .label("Details")
                        .text_size(px(crate::theme::META_SIZE));
                        let band =
                            bounds.and_then(|anchor| startup_details_band(anchor, window, cx));
                        startup_details_disclosure(
                            trigger,
                            &details_failure,
                            (bounds, band),
                            current,
                            Some(details_view.clone()),
                        )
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

    fn retry_startup_failure(
        &mut self,
        failure: &Rc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;

        if self.destination != AppDestination::Settings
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

    fn render_runtime_startup_details(
        &self,
        error: Rc<str>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::toast_stack::ToastWindowExt as _;

        let dismissed = self
            .runtime_startup_toast_dismissed
            .as_ref()
            .is_some_and(|failure| Rc::ptr_eq(failure, &error));
        div()
            .px(px(spacing::LG))
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .flex_shrink_0()
            .when(
                dismissed && !window.has_toast::<RuntimeStartupToast>(cx),
                |content| {
                    content
                        .child(
                            crate::components::action_button(
                                "runtime-bootstrap-content-retry",
                                crate::components::ActionVariant::Outline,
                                crate::components::ActionSize::Default,
                            )
                            .label("Retry starting Hull")
                            .on_click(cx.listener({
                                let failure = error.clone();
                                move |shell, _, window, cx| {
                                    shell.retry_startup_failure(&failure, window, cx)
                                }
                            })),
                        )
                        .child(startup_details_disclosure(
                            crate::components::action_button(
                                "runtime-bootstrap-content-details",
                                crate::components::ActionVariant::Outline,
                                crate::components::ActionSize::Default,
                            )
                            .label("Details"),
                            &error,
                            (None, None),
                            {
                                let view = cx.weak_entity();
                                let failure = error.clone();
                                let destination = self.destination;
                                move |window, cx| {
                                    view.upgrade().is_some_and(|shell| {
                                        let shell = shell.read(cx);
                                        shell.destination == destination
                                            && shell.runtime_bootstrap_task.is_none()
                                            && same_startup_failure(
                                                shell.runtime_startup_error.as_ref(),
                                                Some(&failure),
                                            )
                                            && same_startup_failure(
                                                shell.runtime_startup_toast_dismissed.as_ref(),
                                                Some(&failure),
                                            )
                                            && !window.has_toast::<RuntimeStartupToast>(cx)
                                    })
                                }
                            },
                            None,
                        ))
                },
            )
            .into_any_element()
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
                empty_state(
                    "Seat unavailable",
                    "This seat isn’t available right now. Select another seat from the sidebar.",
                    cx,
                )
                .debug_selector(|| "seat-unavailable".into())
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
