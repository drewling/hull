use super::*;
use crate::components::{
    ActionSize, ActionVariant, MenuStyle as _, action_button, inset_focus_control,
};
use crate::hull_spinner::HULL_SPINNER_INLINE_SIZE;
use crate::hull_spinner::hull_spinner_inked;
use crate::theme::{CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, spacing};
use crate::voice_controls::{VoiceControlHandlers, render_voice_controls};
use gpui::{AnyElement, ClickEvent};
use gpui_component::{Disableable, Icon, IconName, Sizable, progress::ProgressCircle};

impl Composer {
    pub(super) fn emit(cx: &Context<Self>, event: ComposerEvent) -> Listener {
        Rc::new(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(event.clone())))
    }

    pub(super) fn focusable_control(child: impl IntoElement, handler: &Listener) -> gpui::Div {
        let handler = handler.clone();
        div()
            .on_key_down(move |event, window, cx| {
                if crate::components::is_plain_activation(event) {
                    handler(&ClickEvent::default(), window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(child)
    }

    fn action_controls(
        &self,
        presentation: &ComposerPillPresentation,
        dictate_shortcut: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let id = |suffix: &str| format!("{}.{}", self.config.id_prefix, suffix);
        let inline_action = self
            .status
            .recovery_notice
            .as_ref()
            .filter(|notice| notice.inline && !(notice.welcome && self.status.show_open_folder))
            .and_then(|notice| self.recovery_action(notice, window, cx));
        let mut actions = div()
            .flex()
            .items_center()
            .justify_end()
            .flex_shrink_0()
            .gap(px(spacing::ICON_GAP))
            .when_some(self.status.progress.clone(), |this, progress| {
                this.child(Self::progress_indicator(progress, cx))
            });
        if self.config.show_routine {
            let selected = self.status.routine_selected;
            let available = self.config.show_schedule;
            let label = if available { "Schedule" } else { "Run now" };
            let handler = Self::emit(cx, ComposerEvent::RoutineIntent(available && !selected));
            let click_handler = handler.clone();
            let button =
                action_button(id("schedule"), ActionVariant::Selector, ActionSize::Default)
                    .accessibility_label(label)
                    .child(div().text_size(px(META_SIZE)).child(label))
                    .toggled(available && selected)
                    .icon(if available && selected {
                        Icon::new(IconName::Check)
                    } else {
                        Icon::new(gpui_kit::assets::IconName::CalendarClock)
                    })
                    .when(available && selected, |button| {
                        button.border_color(theme.accent).bg(theme.selected)
                    })
                    .tooltip(if available {
                        "Schedule this message"
                    } else {
                        "Run now"
                    })
                    .tab_stop(false)
                    .on_click(move |event, window, cx| click_handler(event, window, cx))
                    .w(px(96.));
            let control = Self::focusable_control(
                inset_focus_control(
                    button,
                    &self.focus.routine,
                    window,
                    cx,
                    (CONTROL_HEIGHT / 2., true),
                ),
                &handler,
            );
            actions = actions.child(control);
        }
        actions
            .when_some(
                self.voice_control_group(&id, dictate_shortcut, window, cx),
                gpui::ParentElement::child,
            )
            .when_some(
                self.context_usage_control(window, cx),
                gpui::ParentElement::child,
            )
            .children(inline_action)
            .child(self.send_control(window, presentation, cx))
            .into_any_element()
    }

    fn context_hover_changed(&mut self, popup: bool, hovered: bool, cx: &mut Context<Self>) {
        if popup {
            self.context_popup_hover = hovered;
        } else {
            self.context_hover = hovered;
        }
        if hovered {
            self.context_close = None;
            self.context_suppressed = false;
            self.context_open = true;
        } else {
            self.context_close = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                // The composer can disappear before the pointer leaves the popup.
                this.update(cx, |this, cx| {
                    if !this.context_hover && !this.context_popup_hover {
                        this.context_open = false;
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        cx.notify();
    }

    pub(super) fn dismiss_context_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_suppressed = true;
        self.context_open = false;
        self.context_popup_hover = false;
        if self.focus.context_usage.is_focused(window) && self.context_blur.is_none() {
            let weak = cx.weak_entity();
            self.context_blur =
                Some(
                    window.on_focus_out(&self.focus.context_usage, cx, move |_, _, cx| {
                        // The composer may close before focus leaves.
                        weak.update(cx, |this, cx| {
                            this.context_suppressed = false;
                            cx.notify();
                        })
                        .ok();
                    }),
                );
        }
        cx.notify();
    }

    fn context_usage_control(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.status.context_usage?;
        let presentation = super::status::context_usage_presentation(
            state.state,
            self.status.context_window_tokens,
            state.previous,
        );
        let theme = cx.hull_theme();
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let color = match presentation.percent {
            Some(percent) if percent >= 95 => theme.status_error,
            Some(percent) if percent >= 80 => theme.status_waiting,
            _ => theme.text_muted,
        };
        let id = format!("{}.context-usage", self.config.id_prefix);
        let percent = presentation
            .percent
            .map_or_else(|| "–".to_owned(), |value| format!("{value}%"));
        let detail = presentation.tooltip.clone();
        let accessibility_label = detail.replace('\n', " · ");
        let listener: Listener = Rc::new(|_, _, _| {});
        let click_handler = listener.clone();
        let button = crate::components::variant_button(id.clone(), ActionVariant::Quiet)
            .accessibility_id(id.clone())
            .accessibility_label(accessibility_label)
            .small()
            .rounded(px(CONTROL_RADIUS))
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::ICON_GAP))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(presentation.percent.map_or_else(
                        || {
                            div()
                                .size(px(crate::theme::ICON_SIZE))
                                .rounded_full()
                                .border_1()
                                .border_dashed()
                                .border_color(theme.border_strong)
                                .into_any_element()
                        },
                        |percent| {
                            ProgressCircle::new(format!("{id}.ring"))
                                .value(f32::from(percent))
                                .color(color)
                                .into_any_element()
                        },
                    ))
                    .when(!narrow, |row| row.child(percent)),
            )
            .into_any_element();
        let trigger = div()
            .debug_selector(|| "context-usage-trigger".to_owned())
            .id(format!("{id}.hover"))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.context_hover_changed(false, *hovered, cx)
            }))
            .child(Self::focusable_control(
                crate::theme::focus_ring(button, &self.focus.context_usage, window, cx),
                &listener,
            ));
        let open = !self.context_suppressed
            && (self.context_open || self.focus.context_usage.is_focused(window));
        let mut popup = gpui_kit::base::Popup::new(format!("{id}.popup"), trigger)
            .anchor(gpui::Anchor::BottomRight)
            .key_context("Popover")
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    this.dismiss_context_popup(window, cx);
                    cx.stop_propagation();
                }),
            );
        if open {
            popup = popup.content(
                div()
                    .debug_selector(|| "context-usage-details".to_owned())
                    .id(format!("{id}.details"))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.context_hover_changed(true, *hovered, cx)
                    }))
                    .menu_surface_style(cx)
                    .p(px(spacing::COMPACT))
                    .max_w(window.bounds().size.width.min(px(296.)) - px(16.))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text)
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(
                        match presentation.percent {
                            Some(percent) => format!("Context usage · {percent}%"),
                            None => "Context usage".to_owned(),
                        },
                    ))
                    .child(detail),
            );
        }
        Some(popup.into_any_element())
    }

    pub(super) fn toolbar(
        &self,
        window: &mut Window,
        presentation: &ComposerPillPresentation,
        dictate_shortcut: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut selectors = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(spacing::XS))
            .flex_1()
            .min_w(px(0.0))
            .child(self.attachment_button(window, cx));
        if self.config.show_model_chip && self.status.model_chip_state != ModelChipState::Hidden {
            selectors = selectors.child(self.model_chip(window, cx));
        }
        if let Some((route, effort)) = &self.status.effort {
            selectors = selectors.child(self.effort_chip(route, effort.clone(), cx));
        }
        let actions = self.action_controls(presentation, dictate_shortcut, window, cx);

        div()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .flex()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .child(selectors)
            .child(actions)
            .into_any_element()
    }

    fn attachment_button(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = format!("{}.attach-file", self.config.id_prefix);
        let disabled =
            self.status.host_unavailable || self.status.attachment_busy || self.status.sending;
        let icon = Icon::new(IconName::Plus);
        let listener = Self::emit(cx, ComposerEvent::AttachFile);
        let click_handler = listener.clone();
        let button = crate::components::action_button(
            id.clone(),
            crate::components::ActionVariant::Selector,
            crate::components::ActionSize::Small,
        )
        .size(px(CONTROL_HEIGHT_SM))
        .p_0()
        .rounded_full()
        .accessibility_id(id)
        .accessibility_label("Attach file. Up to 32 MiB per file.")
        .tooltip("Up to 32 MiB per file.")
        .icon(icon)
        .disabled(disabled)
        .tab_stop(false)
        .on_click(move |event, window, cx| click_handler(event, window, cx))
        .into_any_element();
        let ring = crate::theme::round_focus_ring(
            button,
            &self.focus.attach_file,
            window,
            cx,
            (CONTROL_HEIGHT_SM, CONTROL_HEIGHT_SM),
        );
        let control = Self::focusable_control(ring, &listener);
        let selector = format!("{}.attach-file", self.config.id_prefix);
        div()
            .debug_selector(move || selector.clone())
            .child(control)
            .into_any_element()
    }

    fn send_control(
        &self,
        window: &Window,
        presentation: &ComposerPillPresentation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let (config, status) = (&self.config, &self.status);
        let id = format!("{}.send", config.id_prefix);
        let stop_action = !presentation.send_disabled && (status.stop_active || status.sending);
        let spinner_ink = if presentation.send_disabled {
            theme.disabled_text
        } else {
            theme.on_accent
        };
        let tooltip = if status.stop_active {
            "Stop (Esc)".to_owned()
        } else if config.id_prefix == "seat-chat" && !presentation.send_disabled {
            "Send message · ⌘↩ sends once with the other busy-seat delivery".to_owned()
        } else {
            status
                .send_disabled_reason
                .clone()
                .unwrap_or_else(|| presentation.send_accessibility_label.clone())
        };
        let handler = Self::emit(
            cx,
            if status.stop_active {
                ComposerEvent::Stop
            } else {
                ComposerEvent::Send
            },
        );
        let click_handler = handler.clone();
        let send_button = crate::components::action_button(
            id.clone(),
            if stop_action {
                crate::components::ActionVariant::Icon
            } else {
                crate::components::ActionVariant::Primary
            },
            crate::components::ActionSize::Default,
        )
        .size(px(CONTROL_HEIGHT))
        .p_0()
        .rounded_full()
        .accessibility_id(id)
        .accessibility_label(presentation.send_accessibility_label.clone())
        .tooltip(tooltip)
        .child(if status.stop_active {
            Icon::new(IconName::Square).into_any_element()
        } else if status.sending {
            hull_spinner_inked(HULL_SPINNER_INLINE_SIZE, spinner_ink, spinner_ink, cx)
        } else {
            Icon::new(IconName::ArrowUp).into_any_element()
        })
        .when(stop_action, |button| {
            button.bg(theme.text).text_color(theme.on_accent)
        })
        .disabled(presentation.send_disabled)
        .tab_stop(false)
        .on_click(move |event, window, cx| click_handler(event, window, cx))
        .into_any_element();
        let send_button = if presentation.send_disabled {
            send_button
        } else {
            let focus = &self.focus.send;
            let ring = crate::theme::round_focus_ring(
                send_button,
                focus,
                window,
                cx,
                (CONTROL_HEIGHT, CONTROL_HEIGHT),
            );
            Self::focusable_control(ring, &handler).into_any_element()
        };
        let selector = format!("{}.send", config.id_prefix);
        div()
            .debug_selector(move || selector.clone())
            .child(send_button)
            .into_any_element()
    }

    fn voice_control_group(
        &self,
        id: &impl Fn(&str) -> String,
        shortcut: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dictation = self.dictation.clone();
        let voice = |act: fn(&mut Dictation, &mut Window, &mut Context<Dictation>)| {
            dictation.clone().map(|dictation| {
                Rc::new(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    dictation.update(cx, |dictation, cx| act(dictation, window, cx));
                }) as Listener
            })
        };
        let missing = self
            .dictation
            .as_ref()
            .is_some_and(|dictation| dictation.read(cx).model_missing());
        // With no model there is nothing to record, so the button leads to where it can be installed.
        let open_voice_settings: Listener = Rc::new(|_: &ClickEvent, window, cx| {
            window.dispatch_action(Box::new(crate::keymap::OpenVoiceSettings), cx);
        });
        let handlers = VoiceControlHandlers {
            record: if missing {
                Some(open_voice_settings)
            } else {
                voice(|dictation, _, cx| dictation.begin(cx))
            },
            stop: voice(|dictation, _, cx| dictation.stop(cx)),
            cancel: voice(|dictation, _, cx| dictation.cancel(cx)),
            discard: voice(Dictation::discard),
            hold_press: crate::dictation::hold_to_talk_enabled(cx)
                .then(|| voice(|dictation, _, cx| dictation.hold_press(cx)))
                .flatten(),
            hold_release: voice(|dictation, _, cx| dictation.hold_button_release(cx)),
        };
        render_voice_controls(&crate::voice_controls::VoiceControlProps {
            id_prefix: &id("voice"),
            state: self.voice_state(cx),
            status: None,
            disabled_reason: missing
                .then(|| crate::voice_controls::MODEL_MISSING_TOOLTIP.to_owned()),
            shortcut,
            handlers: &handlers,
            record_enabled: crate::voice_controls::voice_record_enabled(missing),
            model_missing: self
                .dictation
                .as_ref()
                .is_some_and(|dictation| dictation.read(cx).model_confirmed_missing()),
            interactions_disabled: false,
            focus_handles: Some(&self.focus),
            action_focus: None,
            cx,
            window: Some(window),
        })
    }
}
