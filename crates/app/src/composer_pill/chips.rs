use super::*;
use crate::composer_pill::COMPOSER_ACTION_SIZE;
use crate::hull_spinner::HULL_SPINNER_INLINE_SIZE;
use crate::hull_spinner::hull_spinner_inked;
use crate::theme::{CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, spacing};
use crate::voice_controls::{VoiceControlHandlers, render_voice_controls};
use gpui::{AnyElement, ClickEvent};
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    progress::ProgressCircle,
};

impl Composer {
    pub(super) fn emit(cx: &Context<Self>, event: ComposerEvent) -> Listener {
        Rc::new(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(event.clone())))
    }

    fn routine_mode_button(
        id: String,
        is_schedule: bool,
        selected: bool,
        handler: &Listener,
        focus: &FocusHandle,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let (label, tooltip) = if is_schedule {
            ("Schedule", "Run on a schedule")
        } else {
            ("Run now", "Run now")
        };
        let click_handler = handler.clone();
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(label)
            .label(label)
            .small()
            .ghost()
            // The segments sit inside the group's 1px outline and 1px padding, so they are
            // two pixels shorter than the group and never poke through its border.
            .rounded(px(CONTROL_RADIUS - spacing::XXXS))
            .h(px(CONTROL_HEIGHT_SM))
            .toggled(selected)
            .selected(selected)
            .border_1()
            .border_color(theme.border.opacity(0.))
            .when(selected, |button| {
                button
                    .bg(theme.selected)
                    .border_color(theme.border)
                    .text_color(theme.text)
            })
            .tooltip(tooltip)
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .into_any_element();
        Self::focusable_control(crate::theme::focus_ring(button, focus, window, cx), handler)
            .into_any_element()
    }

    pub(super) fn focusable_control(child: gpui::Div, handler: &Listener) -> gpui::Div {
        let handler = handler.clone();
        div()
            .on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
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
            .filter(|notice| notice.inline && !self.status.show_open_folder)
            .and_then(|notice| self.recovery_action(notice, cx));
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
            let mut routine_controls = div()
                .flex()
                .items_center()
                .h(px(CONTROL_HEIGHT))
                .p_px()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .child(Self::routine_mode_button(
                    id("routine"),
                    false,
                    !self.status.routine_selected,
                    &Self::emit(cx, ComposerEvent::RoutineIntent(false)),
                    &self.focus.routine,
                    window,
                    cx,
                ));
            if self.config.show_schedule {
                routine_controls = routine_controls.child(Self::routine_mode_button(
                    id("schedule"),
                    true,
                    self.status.routine_selected,
                    &Self::emit(cx, ComposerEvent::RoutineIntent(true)),
                    &self.focus.schedule,
                    window,
                    cx,
                ));
            }
            actions = actions.child(routine_controls);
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

    fn context_usage_control(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.status.context_usage?;
        let presentation = super::status::context_usage_presentation(state);
        // A ring with no computable percentage (unknown or partial usage) reads as a broken control.
        presentation.percent?;
        let theme = cx.hull_theme();
        let color = match presentation.percent {
            Some(percent) if percent >= 95 => theme.status_error,
            Some(percent) if percent >= 80 => theme.status_waiting,
            _ => theme.text_muted,
        };
        let id = format!("{}.context-usage", self.config.id_prefix);
        let percent = presentation
            .percent
            .map_or_else(|| "–".to_owned(), |value| format!("{value}%"));
        let accessibility_label = presentation.tooltip.clone();
        let listener: Listener = Rc::new(|_, _, _| {});
        let click_handler = listener.clone();
        let button = Button::new(id.clone())
            .accessibility_id(id.clone())
            .accessibility_label(accessibility_label)
            .tooltip(presentation.tooltip)
            .small()
            .ghost()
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
                    .child(
                        ProgressCircle::new(format!("{id}.ring"))
                            .value(f32::from(presentation.percent.unwrap_or_default()))
                            .color(color),
                    )
                    .child(percent),
            )
            .into_any_element();
        Some(
            Self::focusable_control(
                crate::theme::focus_ring(button, &self.focus.context_usage, window, cx),
                &listener,
            )
            .into_any_element(),
        )
    }

    pub(super) fn toolbar(
        &self,
        window: &Window,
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
            selectors = selectors.child(self.effort_chip(route, *effort, cx));
        }
        if let Some(scope) = &self.status.project_scope {
            selectors = selectors.child(self.project_chip(scope, cx));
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
        let disabled = self.status.attachment_busy || self.status.sending;
        let icon = Icon::new(IconName::Plus).when(!disabled, |icon| {
            icon.text_color(cx.hull_theme().text_muted)
        });
        let listener = Self::emit(cx, ComposerEvent::AttachFile);
        let click_handler = listener.clone();
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label("Attach file. Files up to 5 MiB.")
            .tooltip("Files up to 5 MiB.")
            .icon(icon)
            .small()
            .size(px(CONTROL_HEIGHT_SM))
            .rounded_full()
            .ghost()
            .disabled(disabled)
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .into_any_element();
        let ring = crate::theme::round_focus_ring(
            button,
            &self.focus.attach_file,
            window,
            cx,
            CONTROL_HEIGHT_SM,
        );
        let control = Self::focusable_control(ring, &listener);
        let selector = format!("{}.attach-file", self.config.id_prefix);
        let control = div()
            .relative()
            .debug_selector(move || selector.clone())
            .child(control);
        #[cfg(target_os = "macos")]
        let control = control.when(
            !disabled && super::control_glass::enabled(window),
            |control| {
                control.child(super::control_glass::backplate(
                    format!("{}.attach-file-glass", self.config.id_prefix),
                    CONTROL_HEIGHT_SM / 2.,
                ))
            },
        );
        control.into_any_element()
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
        #[cfg(target_os = "macos")]
        let glass = self.status.glow == ComposerGlow::Hull
            && !presentation.send_disabled
            && !status.stop_active
            && !status.sending
            && super::control_glass::enabled(window);
        #[cfg(not(target_os = "macos"))]
        let glass = false;
        let (send_fill, send_text) = if presentation.send_disabled {
            (theme.disabled_surface, theme.disabled_text)
        } else if status.stop_active || status.sending {
            (theme.text, theme.on_accent)
        } else {
            (theme.send_fallback, theme.send_foreground)
        };
        let send_fill = if glass {
            send_fill.opacity(0.)
        } else {
            send_fill
        };
        let tooltip = if status.stop_active {
            "Stop (Esc)".to_owned()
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
        let send_button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(presentation.send_accessibility_label.clone())
            .tooltip(tooltip)
            .child(if status.stop_active {
                Icon::new(IconName::Square).into_any_element()
            } else if status.sending {
                hull_spinner_inked(HULL_SPINNER_INLINE_SIZE, send_text, send_text, cx)
            } else {
                Icon::new(IconName::ArrowUp)
                    .when(presentation.send_disabled, |icon| {
                        icon.text_color(theme.text_faint)
                    })
                    .into_any_element()
            })
            .size(px(COMPOSER_ACTION_SIZE))
            .rounded_full()
            .bg(send_fill)
            .text_color(send_text)
            .disabled(presentation.send_disabled)
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .into_any_element();
        let send_button = if presentation.send_disabled {
            send_button
        } else {
            let focus = &self.focus.send;
            let ring = if status.stop_active || status.sending {
                crate::theme::focus_ring(send_button, focus, window, cx)
            } else {
                crate::theme::round_focus_ring(send_button, focus, window, cx, COMPOSER_ACTION_SIZE)
            };
            Self::focusable_control(ring, &handler).into_any_element()
        };
        let selector = format!("{}.send", config.id_prefix);
        let control = div()
            .relative()
            .debug_selector(move || selector.clone())
            .child(send_button);
        #[cfg(target_os = "macos")]
        let control = control.when(glass, |control| {
            control.child(super::control_glass::backplate(
                format!("{}.send-glass", config.id_prefix),
                COMPOSER_ACTION_SIZE / 2.0,
            ))
        });
        control.into_any_element()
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
        #[cfg(target_os = "macos")]
        let ready_backplate = (!missing && super::control_glass::enabled(window)).then(|| {
            super::control_glass::backplate(id("dictate-glass"), COMPOSER_ACTION_SIZE / 2.)
                .into_any_element()
        });
        #[cfg(not(target_os = "macos"))]
        let ready_backplate = None;
        render_voice_controls(
            &crate::voice_controls::VoiceControlProps {
                id_prefix: &id("voice"),
                state: self.voice_state(cx),
                status: None,
                disabled_reason: missing
                    .then(|| crate::voice_controls::MODEL_MISSING_TOOLTIP.to_owned()),
                shortcut,
                handlers: &handlers,
                record_enabled: crate::voice_controls::voice_record_enabled(missing),
                interactions_disabled: false,
                focus_handles: Some(&self.focus),
                action_focus: None,
                stop_focus: None,
                cx,
                window: Some(window),
            },
            ready_backplate,
        )
    }
}
