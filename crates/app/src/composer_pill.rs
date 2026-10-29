use std::{cell::RefCell, rc::Rc};

use gpui::{
    Anchor, App, ClickEvent, Entity, FocusHandle, Focusable, RenderOnce, Styled, Window, div,
    prelude::*, px,
};
use gpui_component::spinner::Spinner;
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{IndentInline, OutdentInline, Textarea, TextareaState},
    menu::{PopupMenu, PopupMenuItem},
    popover::Popover,
};
use hull_core::SeatModelTarget;

use crate::keymap::{self, ActionId, KeymapState};
use crate::theme::{
    COMPOSER_ACTION_SIZE, COMPOSER_INPUT_SIZE, CONTROL_HEIGHT_SM, CONTROL_RADIUS, ICON_SIZE_SM,
    META_SIZE, RECOVERY_NOTICE_MIN_MESSAGE_WIDTH, SURFACE_RADIUS, Theme, spacing,
};

mod model_menu;

const MIN_LINES: usize = 3;
const MAX_LINES: usize = 10;
const LINE_HEIGHT: f32 = 20.0;
const APPROX_CHARS_PER_LINE: usize = 72;
const CHIP_LABEL_MAX_CHARS: usize = 28;
const CHIP_MAX_WIDTH: f32 = 240.0;
const CHIP_LABEL_MAX_WIDTH: f32 = 184.0;

fn truncate_chip_label(label: &str) -> String {
    let mut chars = label.chars();
    let visible = chars
        .by_ref()
        .take(CHIP_LABEL_MAX_CHARS)
        .collect::<String>();
    if chars.next().is_some() {
        format!("{visible}…")
    } else {
        visible
    }
}

fn progress_indicator(progress: String, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(spacing::ICON_GAP))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(Spinner::new().small().color(theme.text_muted.into()))
        .child(progress)
}

pub(crate) type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type KeyListener = Rc<dyn Fn(&gpui::KeyDownEvent, &mut Window, &mut App)>;
pub(crate) type ModelMenuState = Rc<RefCell<Option<Entity<PopupMenu>>>>;
pub(crate) type ModelChoiceListener = Rc<dyn Fn(&SeatModelTarget, &mut Window, &mut App)>;
pub(crate) type ModelMenuOpenListener = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct ModelPickerChoice {
    pub label: String,
    pub detail: String,
    pub target: Option<SeatModelTarget>,
    pub selected: bool,
    pub disabled_reason: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ComposerPillFocusHandles {
    pub project: FocusHandle,
    pub seat: FocusHandle,
    pub model: FocusHandle,
    pub voice: FocusHandle,
    pub voice_cancel: FocusHandle,
    pub voice_stop: FocusHandle,
    pub voice_discard: FocusHandle,
    pub send: FocusHandle,
    pub recovery_actions: Vec<FocusHandle>,
}

#[derive(Clone)]
pub(crate) struct ComposerRecoveryAction {
    pub label: String,
    pub listener: Listener,
}

#[derive(Clone)]
pub(crate) struct ComposerRecoveryNotice {
    pub message: String,
    pub action_label: String,
    pub actions: Vec<ComposerRecoveryAction>,
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ComposerFocusMode {
    Modal,
    Inline,
}

fn move_composer_focus(
    order: &[FocusHandle],
    traps_focus: bool,
    backwards: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(current) = order.iter().position(|focus| focus.is_focused(window)) {
        if traps_focus {
            let next = if backwards {
                if current == 0 {
                    order.len() - 1
                } else {
                    current - 1
                }
            } else {
                (current + 1) % order.len()
            };
            order[next].focus(window, cx);
        } else if backwards && current > 0 {
            order[current - 1].focus(window, cx);
        } else if !backwards && current + 1 < order.len() {
            order[current + 1].focus(window, cx);
        } else if backwards {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
    } else if backwards {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
}

/// Data and stable IDs for one reusable composer pill instance.
#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)] // Independent control visibility and state belong to the parent.
pub(crate) struct ComposerPillProps {
    pub id_prefix: String,
    pub editor: Entity<TextareaState>,
    pub input_label: String,
    pub send_label: String,
    pub empty_send_label: String,
    pub max_width: f32,
    pub show_schedule: bool,
    pub show_routine: bool,
    pub routine_selected: bool,
    pub project: String,
    pub seat: String,
    pub model: String,
    pub model_choices: Vec<ModelPickerChoice>,
    pub model_menu_open: bool,
    pub model_menu: ModelMenuState,
    pub model_menu_status: Option<String>,
    pub recovery_notice: Option<ComposerRecoveryNotice>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub send_disabled_reason: Option<String>,
    pub progress: Option<String>,
    pub sending: bool,
    pub model_picker_enabled: bool,
    pub theme: Theme,
    pub schedule_focus: FocusHandle,
    pub routine_focus: FocusHandle,
    pub focus_handles: ComposerPillFocusHandles,
    pub focus_mode: ComposerFocusMode,
}

/// Parent-owned actions keep runtime and store access outside this presentation component.
#[derive(Clone, Default)]
pub(crate) struct ComposerPillHandlers {
    pub project: Option<Listener>,
    pub seat: Option<Listener>,
    pub model: Option<Listener>,
    pub model_choice: Option<ModelChoiceListener>,
    pub model_menu_open: Option<ModelMenuOpenListener>,
    pub schedule: Option<Listener>,
    pub schedule_key: Option<KeyListener>,
    pub routine: Option<Listener>,
    pub routine_key: Option<KeyListener>,
    pub send: Option<Listener>,
    pub retry: Option<Listener>,
    pub voice_record: Option<Listener>,
    pub voice_stop: Option<Listener>,
    pub voice_cancel: Option<Listener>,
    pub voice_discard: Option<Listener>,
    pub capture_key_down: Option<KeyListener>,
    pub key_down: Option<KeyListener>,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
#[derive(IntoElement)]
pub(crate) struct ComposerPill {
    props: ComposerPillProps,
    handlers: ComposerPillHandlers,
    voice_state: VoiceControlState,
    voice_status: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum VoiceControlState {
    #[default]
    Hidden,
    Ready,
    Starting,
    Cancelling,
    Recording,
    Transcribing,
    Draft,
    DraftEdited,
    Failed,
}

#[derive(Debug, Eq, PartialEq)]
struct ComposerPillPresentation {
    lines: usize,
    send_disabled: bool,
    send_accessibility_label: String,
}

fn presentation(
    ask: &str,
    sending: bool,
    voice_busy: bool,
    has_send_handler: bool,
    disabled_reason: Option<&str>,
) -> ComposerPillPresentation {
    let lines = ask
        .lines()
        .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
        .sum::<usize>()
        .max(1)
        .clamp(MIN_LINES, MAX_LINES);
    let ask_is_empty = ask.trim().is_empty();
    let send_disabled =
        sending || voice_busy || ask_is_empty || !has_send_handler || disabled_reason.is_some();
    let send_accessibility_label = if sending {
        "Sending work".to_owned()
    } else if voice_busy {
        "Send work unavailable: voice capture or transcription is in progress".to_owned()
    } else if let Some(reason) = disabled_reason {
        format!("Send work unavailable: {reason}")
    } else if ask_is_empty {
        "Send work unavailable: Write a task to start".to_owned()
    } else if !has_send_handler {
        "Send work unavailable".to_owned()
    } else {
        "Send work".to_owned()
    };
    ComposerPillPresentation {
        lines,
        send_disabled,
        send_accessibility_label,
    }
}

impl ComposerPill {
    pub(crate) fn new(props: ComposerPillProps) -> Self {
        Self {
            props,
            handlers: ComposerPillHandlers::default(),
            voice_state: VoiceControlState::Hidden,
            voice_status: None,
        }
    }

    pub(crate) fn handlers(mut self, handlers: ComposerPillHandlers) -> Self {
        self.handlers = handlers;
        self
    }

    pub(crate) fn voice_controls(
        mut self,
        state: VoiceControlState,
        status: Option<String>,
    ) -> Self {
        self.voice_state = state;
        self.voice_status = status;
        self
    }

    fn chip(
        id: String,
        label: String,
        icon: IconName,
        handler: Option<Listener>,
        focus: Option<&FocusHandle>,
        window: &Window,
        theme: &Theme,
    ) -> impl IntoElement {
        if let Some(handler) = handler {
            let visible_label = truncate_chip_label(&label);
            let key_handler = handler.clone();
            let button = Button::new(id.clone())
                .accessibility_id(id)
                .accessibility_label(format!("Choose {label}"))
                .icon(icon)
                .label(visible_label)
                .small()
                .ghost()
                .rounded(px(CONTROL_RADIUS))
                .h(px(CONTROL_HEIGHT_SM))
                .max_w(px(CHIP_MAX_WIDTH))
                .px(px(spacing::ICON_GAP))
                .gap(px(spacing::ICON_GAP))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .border_1()
                .border_color(theme.border)
                .dropdown_caret(true)
                .tab_stop(false)
                .on_click(move |event, window, cx| handler(event, window, cx))
                .into_any_element();
            if let Some(focus) = focus {
                div()
                    .on_key_down(move |event, window, cx| {
                        if !event.is_held
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            key_handler(&ClickEvent::default(), window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .child(crate::theme::focus_ring(button, focus, window, theme))
                    .into_any_element()
            } else {
                button
            }
        } else {
            let chip = div()
                .id(id)
                .h(px(CONTROL_HEIGHT_SM))
                .px(px(spacing::ICON_GAP))
                .flex()
                .items_center()
                .gap(px(spacing::ICON_GAP))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(Icon::new(icon).size(px(ICON_SIZE_SM)))
                .child(
                    div()
                        .max_w(px(CHIP_LABEL_MAX_WIDTH))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(label),
                );
            if let Some(focus) = focus {
                crate::theme::focus_ring(chip, focus, window, theme).into_any_element()
            } else {
                chip.into_any_element()
            }
        }
    }

    fn model_chip(&self, window: &Window, theme: &Theme) -> gpui::AnyElement {
        let id = format!("{}.model", self.props.id_prefix);
        let label = self.props.model.clone();
        let choices = self.props.model_choices.clone();
        let status = self.props.model_menu_status.clone();
        let open = self.props.model_menu_open;
        let handler = self.handlers.model_choice.clone();
        let open_handler = self.handlers.model_menu_open.clone();
        let focus = Some(&self.props.focus_handles.model);
        let visible_label = truncate_chip_label(&label);
        let trigger = Button::new(id.clone())
            .accessibility_id(id.clone())
            .accessibility_label(format!("Model: {label}"))
            .tooltip("Choose the model for this seat")
            .icon(IconName::Cpu)
            .label(visible_label)
            .small()
            .ghost()
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT_SM))
            .max_w(px(CHIP_MAX_WIDTH))
            .px(px(spacing::ICON_GAP))
            .gap(px(spacing::ICON_GAP))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .border_1()
            .border_color(theme.border)
            .dropdown_caret(true)
            .tab_stop(false)
            .when_some(open_handler.clone(), |button, handler| {
                button.on_key_down(move |event, window, cx| {
                    if !event.is_held && event.keystroke.key.as_str() == "down" {
                        handler(&true, window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                })
            });
        let choices_for_menu = choices.clone();
        let choice_handler = handler.clone();
        let return_focus = focus.cloned();
        let row_theme = *theme;
        let keyboard_open = open_handler.clone();
        let content_menu = self.props.model_menu.clone();
        let open_menu = content_menu.clone();
        let popover = Popover::new(format!("{id}.popover"))
            .when_some(focus, |popover, focus| popover.track_focus(focus))
            .appearance(false)
            .trigger(trigger)
            .anchor(Anchor::BottomLeft)
            .open(open)
            .on_open_change(move |open, window, cx| {
                if !open {
                    *open_menu.borrow_mut() = None;
                }
                if let Some(handler) = &open_handler {
                    handler(open, window, cx);
                }
            })
            .content(move |_, window, cx| {
                if let Some(menu) = content_menu.borrow().clone() {
                    return menu;
                }
                let menu = PopupMenu::build(window, cx, {
                    let choices = choices_for_menu.clone();
                    let handler = choice_handler.clone();
                    let status = status.clone();
                    let action_focus = return_focus.clone();
                    move |mut menu, _, _| {
                        if let Some(status) = status {
                            menu = menu.item(PopupMenuItem::new(status).disabled(true));
                        }
                        for choice in choices.iter().cloned() {
                            menu = menu.item(model_menu::choice_item(
                                choice,
                                handler.clone(),
                                row_theme,
                            ));
                        }
                        menu.separator()
                            .item(
                                PopupMenuItem::new("Open Settings")
                                    .action(Box::new(crate::keymap::OpenSettings)),
                            )
                            .label("Applies to the next turn")
                            .min_w(px(crate::theme::MODEL_MENU_MIN_WIDTH))
                            .max_w(px(crate::theme::MODEL_MENU_MAX_WIDTH))
                            .when_some(action_focus, |menu, focus| menu.action_context(focus))
                    }
                });
                let focus_menu = menu.clone();
                window.on_next_frame(move |window, cx| {
                    focus_menu.focus_handle(cx).focus(window, cx);
                });
                let popover = cx.entity().downgrade();
                let return_focus = return_focus.clone();
                window
                    .subscribe(
                        &menu,
                        cx,
                        move |menu, _: &gpui::DismissEvent, window, cx| {
                            let restore_chip = menu.focus_handle(cx).contains_focused(window, cx);
                            if let Some(popover) = popover.upgrade() {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            }
                            if restore_chip && let Some(focus) = &return_focus {
                                focus.focus(window, cx);
                            }
                        },
                    )
                    .detach();
                *content_menu.borrow_mut() = Some(menu.clone());
                menu
            });
        let element = popover.into_any_element();
        let element = if let Some(focus) = focus {
            crate::theme::focus_ring(element, focus, window, theme).into_any_element()
        } else {
            element
        };
        div()
            .id(format!("{id}.keyboard"))
            .on_key_down(move |event, window, cx| {
                if !event.is_held
                    && !open
                    && matches!(event.keystroke.key.as_str(), "enter" | "down" | "space")
                {
                    if let Some(handler) = &keyboard_open {
                        handler(&true, window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }
            })
            .child(element)
            .into_any_element()
    }

    fn routine_button(
        id: String,
        selected: bool,
        handler: Option<Listener>,
        key_handler: Option<KeyListener>,
        focus: &FocusHandle,
        window: &Window,
        theme: &Theme,
    ) -> impl IntoElement {
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label("Routine")
            .label("Routine")
            .icon(IconName::Calendar)
            .small()
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT_SM))
            .toggled(selected)
            .selected(selected)
            .when(selected, |button| button.bg(theme.selected))
            .tooltip("Send this prompt to the project lead as routine intent")
            .disabled(handler.is_none())
            .tab_stop(false)
            .when_some(handler, |button, handler| {
                button.on_click(move |event, window, cx| handler(event, window, cx))
            });
        div()
            .track_focus(focus)
            .tab_stop(true)
            .focus(|style| {
                style
                    .border_1()
                    .border_color(theme.focus)
                    .rounded(px(CONTROL_RADIUS))
            })
            .on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if let Some(handler) = &key_handler {
                        handler(event, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(crate::theme::focus_ring(
                button.into_any_element(),
                focus,
                window,
                theme,
            ))
    }

    fn schedule_button(
        id: String,
        handler: Option<Listener>,
        key_handler: Option<KeyListener>,
        focus: &FocusHandle,
        theme: &Theme,
    ) -> impl IntoElement {
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label("Schedule this work")
            .icon(IconName::Calendar)
            .size(px(COMPOSER_ACTION_SIZE))
            .ghost()
            .rounded_full()
            .focus(|style| style.border_1().border_color(theme.focus))
            .tooltip("Create a routine from this work")
            .disabled(handler.is_none())
            .tab_stop(false)
            .when_some(handler, |button, handler| {
                button.on_click(move |event, window, cx| handler(event, window, cx))
            });
        div()
            .track_focus(focus)
            .tab_stop(true)
            .focus(|style| style.border_1().border_color(theme.focus).rounded_full())
            .on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if let Some(handler) = &key_handler {
                        handler(event, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(button)
    }

    fn focusable_control(
        child: gpui::AnyElement,
        focus: &FocusHandle,
        window: &Window,
        theme: &Theme,
        handler: Option<Listener>,
    ) -> gpui::AnyElement {
        let mut wrapper = div();
        if let Some(handler) = handler {
            wrapper = wrapper.on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    handler(&ClickEvent::default(), window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        }
        wrapper
            .child(crate::theme::focus_ring(child, focus, window, theme))
            .into_any_element()
    }

    fn toolbar(
        &self,
        window: &Window,
        theme: &Theme,
        presentation: &ComposerPillPresentation,
        _schedule_shortcut: Option<String>,
    ) -> gpui::AnyElement {
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let model_handler = self
            .props
            .model_picker_enabled
            .then(|| self.handlers.model.clone())
            .flatten();
        let focus_handles = &self.props.focus_handles;
        let project_handler = self.handlers.project.clone();
        let project_focus = project_handler.as_ref().map(|_| &focus_handles.project);
        let seat_handler = self.handlers.seat.clone();
        let seat_focus = seat_handler.as_ref().map(|_| &focus_handles.seat);
        let send_button = self.send_control(window, theme, presentation);

        let selectors = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .flex_1()
            .min_w(px(0.0))
            .child(Self::chip(
                id("project"),
                self.props.project.clone(),
                IconName::Folder,
                project_handler,
                project_focus,
                window,
                theme,
            ))
            .child(Self::chip(
                id("seat"),
                self.props.seat.clone(),
                IconName::User,
                seat_handler,
                seat_focus,
                window,
                theme,
            ))
            .child(if self.props.model_picker_enabled {
                self.model_chip(window, theme)
            } else {
                Self::chip(
                    id("model"),
                    self.props.model.clone(),
                    IconName::Cpu,
                    model_handler,
                    None,
                    window,
                    theme,
                )
                .into_any_element()
            });
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(spacing::ICON_GAP))
            .when_some(self.props.progress.clone(), |this, progress| {
                this.child(progress_indicator(progress, theme))
            })
            .when(self.props.show_schedule, |this| {
                this.child(Self::schedule_button(
                    id("schedule"),
                    self.handlers.schedule.clone(),
                    self.handlers.schedule_key.clone(),
                    &self.props.schedule_focus,
                    theme,
                ))
            })
            .when(self.props.show_routine, |this| {
                this.child(Self::routine_button(
                    id("routine"),
                    self.props.routine_selected,
                    self.handlers.routine.clone(),
                    self.handlers.routine_key.clone(),
                    &self.props.routine_focus,
                    window,
                    theme,
                ))
            })
            .when_some(
                self.voice_control_group(&id, window, theme),
                gpui::ParentElement::child,
            )
            .child(send_button);

        div()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .child(selectors)
            .child(actions)
            .into_any_element()
    }

    fn send_control(
        &self,
        window: &Window,
        theme: &Theme,
        presentation: &ComposerPillPresentation,
    ) -> gpui::AnyElement {
        let id = format!("{}.send", self.props.id_prefix);
        let send_fill = if presentation.send_disabled {
            theme.selected
        } else {
            theme.accent
        };
        let send_text = if presentation.send_disabled {
            theme.text_muted
        } else {
            theme.on_accent
        };
        let send_handler = (!presentation.send_disabled)
            .then(|| self.handlers.send.clone())
            .flatten();
        let send_button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(presentation.send_accessibility_label.clone())
            .tooltip(
                self.props
                    .send_disabled_reason
                    .clone()
                    .unwrap_or_else(|| presentation.send_accessibility_label.clone()),
            )
            .icon(if self.props.sending {
                IconName::LoaderCircle
            } else {
                IconName::ArrowUp
            })
            .size(px(COMPOSER_ACTION_SIZE))
            .rounded_full()
            .bg(send_fill)
            .text_color(send_text)
            .disabled(presentation.send_disabled || self.handlers.send.is_none())
            .tab_stop(false)
            .when_some(self.handlers.send.clone(), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .into_any_element();
        if let Some(handler) = send_handler {
            Self::focusable_control(
                send_button,
                &self.props.focus_handles.send,
                window,
                theme,
                Some(handler),
            )
        } else {
            send_button
        }
    }

    fn configure_send_accessibility_label(
        &self,
        ask: &str,
        presentation: &mut ComposerPillPresentation,
    ) {
        if self.props.send_label == "Send work" {
            return;
        }
        presentation.send_accessibility_label = if self.props.sending {
            format!("Sending {}", self.props.send_label.to_lowercase())
        } else if let Some(reason) = self.props.send_disabled_reason.as_deref() {
            format!("{} unavailable: {reason}", self.props.send_label)
        } else if ask.trim().is_empty() {
            self.props.empty_send_label.clone()
        } else if presentation.send_disabled {
            format!("{} unavailable", self.props.send_label)
        } else {
            self.props.send_label.clone()
        };
    }

    fn voice_control_group(
        &self,
        id: &impl Fn(&str) -> String,
        window: &Window,
        theme: &Theme,
    ) -> Option<gpui::AnyElement> {
        let make_button = |suffix: &str,
                           label: &str,
                           icon: IconName,
                           handler: Option<Listener>,
                           focus: &FocusHandle| {
            handler.map(|handler| {
                let button = Button::new(id(suffix))
                    .label(label)
                    .icon(icon)
                    .small()
                    .outline()
                    .on_click(move |event, window, cx| handler(event, window, cx))
                    .into_any_element();
                Self::focusable_control(button, focus, window, theme, None)
            })
        };
        let buttons: Vec<gpui::AnyElement> = match self.voice_state {
            VoiceControlState::Hidden => return None,
            VoiceControlState::Ready | VoiceControlState::Failed => make_button(
                "voice-record",
                "Record",
                IconName::Mic,
                self.handlers.voice_record.clone(),
                &self.props.focus_handles.voice,
            )
            .into_iter()
            .collect::<Vec<_>>(),
            VoiceControlState::Starting | VoiceControlState::Transcribing => make_button(
                "voice-cancel",
                "Cancel",
                IconName::Close,
                self.handlers.voice_cancel.clone(),
                &self.props.focus_handles.voice_cancel,
            )
            .into_iter()
            .collect::<Vec<_>>(),
            VoiceControlState::Cancelling => Vec::new(),
            VoiceControlState::Recording => {
                let cancel = make_button(
                    "voice-cancel",
                    "Cancel",
                    IconName::Close,
                    self.handlers.voice_cancel.clone(),
                    &self.props.focus_handles.voice_cancel,
                );
                let stop = make_button(
                    "voice-stop",
                    "Stop",
                    IconName::Square,
                    self.handlers.voice_stop.clone(),
                    &self.props.focus_handles.voice_stop,
                );
                cancel.into_iter().chain(stop).collect::<Vec<_>>()
            }
            VoiceControlState::Draft => make_button(
                "voice-discard",
                "Discard draft",
                IconName::Close,
                self.handlers.voice_discard.clone(),
                &self.props.focus_handles.voice_discard,
            )
            .into_iter()
            .collect::<Vec<_>>(),
            VoiceControlState::DraftEdited => make_button(
                "voice-discard",
                "Keep edits",
                IconName::Check,
                self.handlers.voice_discard.clone(),
                &self.props.focus_handles.voice_discard,
            )
            .into_iter()
            .collect::<Vec<_>>(),
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(spacing::XS))
                .children(buttons)
                .into_any_element(),
        )
    }

    fn focus_order(
        &self,
        presentation: &ComposerPillPresentation,
        recovery_focus: &[FocusHandle],
        cx: &mut App,
    ) -> Vec<FocusHandle> {
        let mut order = Vec::new();
        if self
            .props
            .recovery_notice
            .as_ref()
            .is_some_and(|notice| !notice.busy)
        {
            order.extend(recovery_focus.iter().cloned());
        }
        order.push(self.props.editor.read(cx).focus_handle(cx));
        if self.props.show_schedule && self.handlers.schedule.is_some() {
            order.push(self.props.schedule_focus.clone());
        }
        if self.props.show_routine && self.handlers.routine.is_some() {
            order.push(self.props.routine_focus.clone());
        }
        if self.handlers.project.is_some() {
            order.push(self.props.focus_handles.project.clone());
        }
        if self.handlers.seat.is_some() {
            order.push(self.props.focus_handles.seat.clone());
        }
        if self.props.model_picker_enabled && self.handlers.model_menu_open.is_some() {
            order.push(self.props.focus_handles.model.clone());
        }
        match self.voice_state {
            VoiceControlState::Hidden | VoiceControlState::Cancelling => {}
            VoiceControlState::Ready | VoiceControlState::Failed => {
                if self.handlers.voice_record.is_some() {
                    order.push(self.props.focus_handles.voice.clone());
                }
            }
            VoiceControlState::Starting | VoiceControlState::Transcribing => {
                if self.handlers.voice_cancel.is_some() {
                    order.push(self.props.focus_handles.voice_cancel.clone());
                }
            }
            VoiceControlState::Recording => {
                if self.handlers.voice_cancel.is_some() {
                    order.push(self.props.focus_handles.voice_cancel.clone());
                }
                if self.handlers.voice_stop.is_some() {
                    order.push(self.props.focus_handles.voice_stop.clone());
                }
            }
            VoiceControlState::Draft | VoiceControlState::DraftEdited => {
                if self.handlers.voice_discard.is_some() {
                    order.push(self.props.focus_handles.voice_discard.clone());
                }
            }
        }
        if !presentation.send_disabled && self.handlers.send.is_some() {
            order.push(self.props.focus_handles.send.clone());
        }
        order
    }

    fn attach_focus_handlers(
        mut pill: gpui::Stateful<gpui::Div>,
        focus_order: Vec<FocusHandle>,
        focus_mode: ComposerFocusMode,
        capture_handler: Option<KeyListener>,
    ) -> gpui::Stateful<gpui::Div> {
        let traps_focus = focus_mode == ComposerFocusMode::Modal;
        let focus_order = Rc::new(focus_order);
        let forward_order = focus_order.clone();
        pill = pill.capture_action(move |_: &IndentInline, window, cx| {
            window.prevent_default();
            move_composer_focus(&forward_order, traps_focus, false, window, cx);
            cx.stop_propagation();
        });
        let reverse_order = focus_order.clone();
        pill = pill.capture_action(move |_: &OutdentInline, window, cx| {
            window.prevent_default();
            move_composer_focus(&reverse_order, traps_focus, true, window, cx);
            cx.stop_propagation();
        });
        pill.capture_key_down(move |event, window, cx| {
            if event.keystroke.key.eq_ignore_ascii_case("tab") {
                window.prevent_default();
                move_composer_focus(
                    &focus_order,
                    traps_focus,
                    event.keystroke.modifiers.shift,
                    window,
                    cx,
                );
                cx.stop_propagation();
            } else if let Some(handler) = &capture_handler {
                handler(event, window, cx);
            }
        })
    }

    fn error_view(
        error: Option<String>,
        retry: Option<Listener>,
        theme: &Theme,
        id_prefix: &str,
    ) -> Option<impl IntoElement> {
        let error = error?;
        let retry_id = format!("{id_prefix}.retry");
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(error)
                .when_some(retry, |this, handler| {
                    this.child(
                        Button::new(retry_id.clone())
                            .accessibility_id(retry_id)
                            .label("Retry")
                            .small()
                            .ghost()
                            .rounded(px(CONTROL_RADIUS))
                            .text_color(theme.text_muted)
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    )
                }),
        )
    }

    fn status_messages(
        voice_status: Option<String>,
        notice: Option<String>,
        theme: &Theme,
    ) -> Vec<gpui::AnyElement> {
        voice_status
            .into_iter()
            .chain(notice)
            .map(|message| {
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(message)
                    .into_any_element()
            })
            .collect()
    }

    fn recovery_notice_view(
        notice: ComposerRecoveryNotice,
        focus_handles: &[FocusHandle],
        theme: &Theme,
        id_prefix: &str,
    ) -> impl IntoElement {
        let actions = notice
            .actions
            .iter()
            .zip(focus_handles)
            .enumerate()
            .map(|(index, (action, focus))| {
                let listener = action.listener.clone();
                let label = action.label.as_str();
                gpui_kit::base::Button::new(format!("{id_prefix}.recovery-action-{index}"))
                    .track_focus(focus)
                    .accessibility_label(label.to_owned())
                    .disabled(notice.busy)
                    .tab_stop(true)
                    .on_click(move |event, window, cx| listener(event, window, cx))
                    .px(px(spacing::SM))
                    .py(px(spacing::XS))
                    .rounded(px(CONTROL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text)
                    .flex_shrink_0()
                    .focus_visible(|style| style.border_2().border_color(theme.focus))
                    .active(|style| style.bg(theme.selected))
                    .styles(|styles| {
                        styles.disabled(|style| {
                            style
                                .bg(theme.disabled_surface)
                                .border_color(theme.disabled_border)
                                .text_color(theme.disabled_text)
                        })
                    })
                    .when(!notice.busy, |button| {
                        button.hover(|style| style.bg(theme.hover))
                    })
                    .child(label.to_owned())
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .justify_between()
            .gap(px(spacing::SM))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(
                div()
                    .min_w(px(RECOVERY_NOTICE_MIN_MESSAGE_WIDTH))
                    .flex_1()
                    .child(notice.message),
            )
            .children(actions)
            .when(notice.busy, |row| {
                row.child(div().flex_shrink_0().child(notice.action_label))
            })
    }

    fn recovery_notice_element(
        props: &ComposerPillProps,
        theme: &Theme,
    ) -> Option<gpui::AnyElement> {
        props.recovery_notice.clone().map(|notice| {
            Self::recovery_notice_view(
                notice,
                &props.focus_handles.recovery_actions,
                theme,
                &props.id_prefix,
            )
            .into_any_element()
        })
    }
}

fn composer_container(
    id: String,
    max_width: f32,
    recovery_notice: Option<gpui::AnyElement>,
    pill: impl IntoElement,
    focus_order: Vec<FocusHandle>,
    focus_mode: ComposerFocusMode,
    capture_handler: Option<KeyListener>,
) -> gpui::AnyElement {
    let composer = div()
        .id(id)
        .w_full()
        .max_w(px(max_width))
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .when_some(recovery_notice, gpui::ParentElement::child)
        .child(pill);
    ComposerPill::attach_focus_handlers(composer, focus_order, focus_mode, capture_handler)
        .into_any_element()
}

impl RenderOnce for ComposerPill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.props.theme;
        let ask = self.props.editor.read(cx).value().to_string();
        let mut presentation = presentation(
            &ask,
            self.props.sending,
            matches!(
                self.voice_state,
                VoiceControlState::Starting
                    | VoiceControlState::Cancelling
                    | VoiceControlState::Recording
                    | VoiceControlState::Transcribing
            ),
            self.handlers.send.is_some(),
            self.props.send_disabled_reason.as_deref(),
        );
        self.configure_send_accessibility_label(&ask, &mut presentation);
        let editor_height =
            px(std::iter::repeat_n(LINE_HEIGHT, presentation.lines).sum::<f32>() + 4.0);
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let schedule_shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::ScheduleWork, keymap));
        let toolbar = self.toolbar(window, &theme, &presentation, schedule_shortcut);
        let focus_order = self.focus_order(
            &presentation,
            &self.props.focus_handles.recovery_actions,
            cx,
        );
        let recovery_notice = Self::recovery_notice_element(&self.props, &theme);

        let mut pill = div()
            .id(id("surface"))
            .w_full()
            .max_w(px(self.props.max_width))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .p(px(spacing::SM))
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow_lg()
            .text_color(theme.text)
            .child(
                Textarea::new(&self.props.editor)
                    .appearance(true)
                    .bordered(true)
                    .disabled(
                        self.props.sending
                            || matches!(
                                self.voice_state,
                                VoiceControlState::Starting
                                    | VoiceControlState::Cancelling
                                    | VoiceControlState::Recording
                                    | VoiceControlState::Transcribing
                            ),
                    )
                    .bg(gpui::transparent_black())
                    .h(editor_height)
                    .w_full()
                    .text_size(px(COMPOSER_INPUT_SIZE))
                    .text_color(theme.text)
                    .accessibility_id(id("input"))
                    .aria_label(self.props.input_label),
            );

        pill = pill
            .children(Self::status_messages(
                self.voice_status,
                self.props.notice,
                &theme,
            ))
            .child(toolbar);
        pill = pill.when_some(
            Self::error_view(
                self.props.error,
                self.handlers.retry,
                &theme,
                &self.props.id_prefix,
            ),
            gpui::ParentElement::child,
        );

        if let Some(handler) = self.handlers.key_down {
            pill = pill.on_key_down(move |event, window, cx| handler(event, window, cx));
        }
        composer_container(
            id("composer"),
            self.props.max_width,
            recovery_notice,
            pill,
            focus_order,
            self.props.focus_mode,
            self.handlers.capture_key_down,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_growth_stays_between_three_and_ten_lines() {
        assert_eq!(presentation("", false, false, true, None).lines, 3);
        assert_eq!(
            presentation(&"x".repeat(216), false, false, true, None).lines,
            3
        );
        assert_eq!(
            presentation(&"x".repeat(217), false, false, true, None).lines,
            4
        );
        assert_eq!(
            presentation(&"x".repeat(72 * 12), false, false, true, None).lines,
            10
        );
    }

    #[test]
    fn empty_ask_disables_send_until_work_is_described() {
        let empty = presentation("  ", false, false, true, None);
        assert!(empty.send_disabled);
        assert_eq!(
            empty.send_accessibility_label,
            "Send work unavailable: Write a task to start"
        );

        let filled = presentation("Ship the feature", false, false, true, None);
        assert!(!filled.send_disabled);
        assert_eq!(filled.send_accessibility_label, "Send work");
    }

    #[test]
    fn seats_loading_disables_send_without_an_inline_warning() {
        let state = presentation(
            "Ship the feature",
            false,
            false,
            true,
            Some("Available seats are still loading."),
        );
        assert!(state.send_disabled);
        assert!(
            state
                .send_accessibility_label
                .contains("Available seats are still loading")
        );
    }

    #[test]
    fn sending_state_disables_send_and_announces_progress() {
        let state = presentation("Ship the feature", true, false, true, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Sending work");
    }

    #[test]
    fn missing_send_handler_disables_the_control() {
        let state = presentation("Ship the feature", false, false, false, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Send work unavailable");
    }

    #[test]
    fn long_chip_names_truncate_without_losing_short_names() {
        assert_eq!(truncate_chip_label("Hull"), "Hull");
        assert_eq!(
            truncate_chip_label("Customer onboarding platform migration for the northern region"),
            "Customer onboarding platform…"
        );
    }
}
