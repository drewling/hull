use super::*;
use crate::hull_spinner::hull_spinner_inked;
use crate::theme::{
    BODY_SIZE, COMPOSER_ACTION_SIZE, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS,
    HULL_SPINNER_INLINE_SIZE, META_SIZE, spacing,
};
use crate::voice_controls::{
    RecordingCancelVisibility, VoiceControlHandlers, render_voice_controls,
};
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

    fn chip(
        id: String,
        label: &str,
        icon: IconName,
        handler: &Listener,
        focus: &FocusHandle,
        window: &Window,
        cx: &App,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let accessibility_label = label
            .strip_prefix("Seat · ")
            .map_or_else(|| format!("Choose {label}"), |name| format!("Seat, {name}"));
        let click_handler = handler.clone();
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(accessibility_label)
            .icon(icon)
            .label(crate::format::ellipsize(label, CHIP_LABEL_MAX_CHARS))
            .small()
            .ghost()
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT_SM))
            .max_w(px(CHIP_MAX_WIDTH))
            .min_w_0()
            .flex_shrink_1()
            .px(px(spacing::ICON_GAP))
            .gap(px(spacing::ICON_GAP))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .border_1()
            .border_color(theme.border)
            .dropdown_caret(true)
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .into_any_element();
        Self::focusable_control(button, focus, window, handler, cx)
            .min_w_0()
            .flex_shrink_1()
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
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT))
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
        Self::focusable_control(button, focus, window, handler, cx).into_any_element()
    }

    fn focusable_control(
        child: AnyElement,
        focus: &FocusHandle,
        window: &Window,
        handler: &Listener,
        cx: &App,
    ) -> gpui::Div {
        let handler = handler.clone();
        div()
            .on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    handler(&ClickEvent::default(), window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(crate::theme::focus_ring(child, focus, window, cx))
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
        let send_button = self.send_control(window, presentation, cx);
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
            .child(send_button)
            .into_any_element()
    }

    fn context_usage_control(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.status.context_usage?;
        let presentation = super::status::context_usage_presentation(state);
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
            Self::focusable_control(button, &self.focus.context_usage, window, &listener, cx)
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
        let id = |suffix: &str| format!("{}.{}", self.config.id_prefix, suffix);
        let mut selectors = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .flex_1()
            .min_w(px(0.0))
            .when_some(self.status.project.clone(), |this, project| {
                this.child(Self::chip(
                    id("project"),
                    &project,
                    IconName::Folder,
                    &Self::emit(cx, ComposerEvent::Project),
                    &self.focus.project,
                    window,
                    cx,
                ))
            })
            .when_some(self.status.seat.clone(), |this, seat| {
                this.child(div().flex_shrink_0().child(Self::chip(
                    id("seat"),
                    &seat,
                    IconName::User,
                    &Self::emit(cx, ComposerEvent::Seat),
                    &self.focus.seat,
                    window,
                    cx,
                )))
            });
        if self.config.show_model_chip {
            selectors = selectors.child(self.model_chip(window, cx));
        }
        let actions = self.action_controls(presentation, dictate_shortcut, window, cx);

        div()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .flex()
            .items_start()
            .gap(px(spacing::ICON_GAP))
            .child(selectors)
            .child(actions)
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
        let (send_fill, send_text) = if presentation.send_disabled {
            (theme.disabled_surface, theme.disabled_text)
        } else {
            (theme.text, theme.on_accent)
        };
        let tooltip = if status.stop_active {
            "Stop (Esc)".to_owned()
        } else if self.is_new_work() && self.voice_state(cx) == VoiceControlState::Recording {
            "Stop recording first".to_owned()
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
                Icon::new(IconName::ArrowUp).into_any_element()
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
            Self::focusable_control(send_button, &self.focus.send, window, &handler, cx)
                .into_any_element()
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
        let handlers = VoiceControlHandlers {
            record: voice(|dictation, _, cx| dictation.begin(cx)),
            stop: voice(|dictation, _, cx| dictation.stop(cx)),
            cancel: voice(|dictation, _, cx| dictation.cancel(cx)),
            discard: voice(Dictation::discard),
            hold_press: crate::dictation::hold_to_talk_enabled(cx)
                .then(|| voice(|dictation, _, cx| dictation.hold_press(cx)))
                .flatten(),
            hold_release: voice(|dictation, _, cx| dictation.hold_button_release(cx)),
        };
        let missing = self
            .dictation
            .as_ref()
            .is_some_and(|dictation| dictation.read(cx).model_missing());
        render_voice_controls(&crate::voice_controls::VoiceControlProps {
            id_prefix: &id("voice"),
            state: self.voice_state(cx),
            recording_cancel_visibility: if self.is_new_work() {
                RecordingCancelVisibility::Hidden
            } else {
                RecordingCancelVisibility::Visible
            },
            status: None,
            new_work_recording_presentation: self.is_new_work(),
            disabled_reason: missing
                .then(|| crate::voice_controls::MODEL_MISSING_TOOLTIP.to_owned()),
            shortcut,
            handlers: &handlers,
            record_enabled: crate::voice_controls::voice_record_enabled(missing),
            focus_handles: Some(&self.focus),
            action_focus: None,
            stop_focus: None,
            cx,
            window: Some(window),
        })
    }

    pub(crate) fn title_row(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.hull_theme();
        let title = self.config.title?;
        let close_id = format!("{}.close", self.config.id_prefix);
        let handler = Self::emit(cx, ComposerEvent::Close);
        let click_handler = handler.clone();
        let close = Button::new(close_id.clone())
            .accessibility_id(close_id)
            .accessibility_label("Close New work")
            .icon(IconName::Close)
            .small()
            .ghost()
            .tooltip("Close (Esc)")
            .text_color(theme.text)
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .into_any_element();
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(Self::focusable_control(
                    close,
                    &self.focus.close,
                    window,
                    &handler,
                    cx,
                ))
                .into_any_element(),
        )
    }

    pub(super) fn example_buttons(
        &self,
        visible: bool,
        interactive: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.hull_theme();
        if !visible {
            return Vec::new();
        }
        NEW_WORK_EXAMPLES
            .iter()
            .enumerate()
            .map(|(index, (label, _prompt))| {
                let handler = Self::emit(cx, ComposerEvent::Example(index));
                let click_handler = handler.clone();
                let button_id = format!("{}.example-{index}", self.config.id_prefix);
                let button = Button::new(button_id.clone())
                    .accessibility_id(button_id)
                    .label(*label)
                    .small()
                    .ghost()
                    .rounded(px(CONTROL_RADIUS))
                    .h(px(CONTROL_HEIGHT_SM))
                    .px(px(spacing::SM))
                    .border_1()
                    .border_color(theme.border)
                    .text_color(if theme.dark {
                        theme.text_muted
                    } else {
                        theme.on_accent
                    })
                    .tab_stop(false)
                    .disabled(!interactive)
                    .on_click(move |event, window, cx| click_handler(event, window, cx))
                    .into_any_element();
                match self.focus.examples.get(index).filter(|_| interactive) {
                    Some(focus) => Self::focusable_control(button, focus, window, &handler, cx)
                        .into_any_element(),
                    None => button,
                }
            })
            .collect()
    }
}
