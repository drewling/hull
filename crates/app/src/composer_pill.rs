use std::rc::Rc;

use gpui::{App, ClickEvent, Entity, RenderOnce, Styled, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{Textarea, TextareaState},
};

use crate::theme::{COMPOSER_ACTION_SIZE, Theme};

const MIN_LINES: usize = 3;
const MAX_LINES: usize = 10;
const LINE_HEIGHT: f32 = 20.0;
const APPROX_CHARS_PER_LINE: usize = 72;

pub(crate) type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type KeyListener = Rc<dyn Fn(&gpui::KeyDownEvent, &mut Window, &mut App)>;

/// Data and stable IDs for one reusable composer pill instance.
#[derive(Clone)]
pub(crate) struct ComposerPillProps {
    pub id_prefix: String,
    pub editor: Entity<TextareaState>,
    pub project: String,
    pub seat: String,
    pub model: String,
    pub error: Option<String>,
    pub send_disabled_reason: Option<String>,
    pub sending: bool,
    pub model_picker_enabled: bool,
    pub theme: Theme,
}

/// Parent-owned actions keep runtime and store access outside this presentation component.
#[derive(Clone, Default)]
pub(crate) struct ComposerPillHandlers {
    pub project: Option<Listener>,
    pub seat: Option<Listener>,
    pub model: Option<Listener>,
    pub schedule: Option<Listener>,
    pub send: Option<Listener>,
    pub retry: Option<Listener>,
    pub voice_action: Option<Listener>,
    pub key_down: Option<KeyListener>,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
#[derive(IntoElement)]
pub(crate) struct ComposerPill {
    props: ComposerPillProps,
    handlers: ComposerPillHandlers,
    voice_enabled: bool,
    voice_draft: bool,
    voice_status: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
struct ComposerPillPresentation {
    lines: usize,
    send_disabled: bool,
    send_accessibility_label: String,
    send_hint: Option<String>,
}

fn presentation(
    ask: &str,
    sending: bool,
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
    let send_disabled = sending || ask_is_empty || !has_send_handler || disabled_reason.is_some();
    let send_accessibility_label = if sending {
        "Sending work".to_owned()
    } else if let Some(reason) = disabled_reason {
        format!("Send work unavailable: {reason}")
    } else if ask_is_empty {
        "Send work unavailable: Write a task to start".to_owned()
    } else if !has_send_handler {
        "Send work unavailable".to_owned()
    } else {
        "Send work".to_owned()
    };
    let send_hint = if sending {
        None
    } else {
        disabled_reason
            .map(str::to_owned)
            .or_else(|| ask_is_empty.then(|| "Write a task to start.".to_owned()))
    };

    ComposerPillPresentation {
        lines,
        send_disabled,
        send_accessibility_label,
        send_hint,
    }
}

impl ComposerPill {
    pub(crate) fn new(props: ComposerPillProps) -> Self {
        Self {
            props,
            handlers: ComposerPillHandlers::default(),
            voice_enabled: false,
            voice_draft: false,
            voice_status: None,
        }
    }

    pub(crate) fn handlers(mut self, handlers: ComposerPillHandlers) -> Self {
        self.handlers = handlers;
        self
    }

    pub(crate) fn voice_preview(
        mut self,
        enabled: bool,
        draft: bool,
        status: Option<String>,
    ) -> Self {
        self.voice_enabled = enabled;
        self.voice_draft = draft;
        self.voice_status = status;
        self
    }

    fn chip(
        id: String,
        label: String,
        icon: IconName,
        handler: Option<Listener>,
        theme: &Theme,
    ) -> impl IntoElement {
        if let Some(handler) = handler {
            Button::new(id.clone())
                .accessibility_id(id)
                .accessibility_label(format!("Choose {label}"))
                .icon(icon)
                .label(label)
                .small()
                .ghost()
                .rounded(px(6.))
                .h(px(24.))
                .px(px(6.))
                .gap(px(5.))
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .border_1()
                .border_color(theme.border)
                .dropdown_caret(true)
                .on_click(move |event, window, cx| handler(event, window, cx))
                .into_any_element()
        } else {
            div()
                .id(id)
                .h(px(24.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child(Icon::new(icon).size(px(12.)))
                .child(
                    div()
                        .max_w(px(184.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(label),
                )
                .into_any_element()
        }
    }

    fn toolbar(&self, theme: &Theme, presentation: &ComposerPillPresentation) -> gpui::AnyElement {
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let model_handler = self
            .props
            .model_picker_enabled
            .then(|| self.handlers.model.clone())
            .flatten();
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

        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(Self::chip(
                id("project"),
                self.props.project.clone(),
                IconName::Folder,
                self.handlers.project.clone(),
                theme,
            ))
            .child(Self::chip(
                id("seat"),
                self.props.seat.clone(),
                IconName::User,
                self.handlers.seat.clone(),
                theme,
            ))
            .child(Self::chip(
                id("model"),
                self.props.model.clone(),
                IconName::Cpu,
                model_handler,
                theme,
            ))
            .child(div().flex_1())
            .child(
                Button::new(id("schedule"))
                    .accessibility_id(id("schedule"))
                    .accessibility_label("Schedule this work")
                    .icon(IconName::Calendar)
                    .size(px(COMPOSER_ACTION_SIZE))
                    .ghost()
                    .rounded_full()
                    .tooltip("Create a routine from this work")
                    .disabled(self.handlers.schedule.is_none())
                    .when_some(self.handlers.schedule.clone(), |button, handler| {
                        button.on_click(move |event, window, cx| handler(event, window, cx))
                    }),
            )
            .when(self.voice_enabled, |this| {
                let (icon, label, tooltip) = if self.voice_draft {
                    (
                        IconName::Close,
                        "Discard sample voice draft",
                        "Discard sample voice draft",
                    )
                } else {
                    (
                        IconName::Mic,
                        "Preview sample voice draft (sample, not speech)",
                        "Preview sample voice draft (sample, not speech)",
                    )
                };
                this.child(
                    Button::new(id("voice-preview"))
                        .accessibility_id(id("voice-preview"))
                        .accessibility_label(label)
                        .icon(icon)
                        .size(px(COMPOSER_ACTION_SIZE))
                        .ghost()
                        .rounded_full()
                        .tooltip(tooltip)
                        .disabled(self.handlers.voice_action.is_none())
                        .when_some(self.handlers.voice_action.clone(), |button, handler| {
                            button.on_click(move |event, window, cx| handler(event, window, cx))
                        }),
                )
            })
            .child(
                Button::new(id("send"))
                    .accessibility_id(id("send"))
                    .accessibility_label(presentation.send_accessibility_label.clone())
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
                    .when_some(self.handlers.send.clone(), |this, handler| {
                        this.on_click(move |event, window, cx| handler(event, window, cx))
                    }),
            )
            .into_any_element()
    }
}

impl RenderOnce for ComposerPill {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.props.theme;
        let ask = self.props.editor.read(cx).value().to_string();
        let presentation = presentation(
            &ask,
            self.props.sending,
            self.handlers.send.is_some(),
            self.props.send_disabled_reason.as_deref(),
        );
        let editor_height =
            px(std::iter::repeat_n(LINE_HEIGHT, presentation.lines).sum::<f32>() + 4.0);
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let toolbar = self.toolbar(&theme, &presentation);

        let mut pill = div()
            .id(id("surface"))
            .w_full()
            .max_w(px(640.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow_lg()
            .text_color(theme.text)
            .child(
                Textarea::new(&self.props.editor)
                    .appearance(false)
                    .bordered(false)
                    .bg(gpui::rgba(0x0000_0000))
                    .h(editor_height)
                    .w_full()
                    .text_size(px(14.))
                    .text_color(theme.text)
                    .accessibility_id(id("input"))
                    .aria_label("Describe the work"),
            );

        if let Some(status) = self.voice_status {
            pill = pill.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(status),
            );
        }

        pill = pill.child(toolbar);

        if let Some(hint) = presentation.send_hint {
            pill = pill.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(hint),
            );
        }

        if let Some(error) = self.props.error {
            pill = pill.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.status_error)
                    .child(error)
                    .when_some(self.handlers.retry, |this, handler| {
                        this.child(
                            Button::new(id("retry"))
                                .accessibility_id(id("retry"))
                                .label("Retry")
                                .small()
                                .ghost()
                                .rounded(px(6.))
                                .text_color(theme.text_muted)
                                .on_click(move |event, window, cx| handler(event, window, cx)),
                        )
                    }),
            );
        }

        if let Some(handler) = self.handlers.key_down {
            pill = pill.on_key_down(move |event, window, cx| handler(event, window, cx));
        }
        pill.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_growth_stays_between_three_and_ten_lines() {
        assert_eq!(presentation("", false, true, None).lines, 3);
        assert_eq!(presentation(&"x".repeat(216), false, true, None).lines, 3);
        assert_eq!(presentation(&"x".repeat(217), false, true, None).lines, 4);
        assert_eq!(
            presentation(&"x".repeat(72 * 12), false, true, None).lines,
            10
        );
    }

    #[test]
    fn empty_ask_disables_send_until_work_is_described() {
        let empty = presentation("  ", false, true, None);
        assert!(empty.send_disabled);
        assert_eq!(
            empty.send_accessibility_label,
            "Send work unavailable: Write a task to start"
        );
        assert_eq!(empty.send_hint.as_deref(), Some("Write a task to start."));

        let filled = presentation("Ship the feature", false, true, None);
        assert!(!filled.send_disabled);
        assert_eq!(filled.send_accessibility_label, "Send work");
    }

    #[test]
    fn no_available_seat_disables_send_and_explains_recovery() {
        let state = presentation(
            "Ship the feature",
            false,
            true,
            Some("No available seat. Add an idle seat to start work."),
        );
        assert!(state.send_disabled);
        assert_eq!(
            state.send_hint.as_deref(),
            Some("No available seat. Add an idle seat to start work.")
        );
        assert!(state.send_accessibility_label.contains("No available seat"));
    }

    #[test]
    fn sending_state_disables_send_and_announces_progress() {
        let state = presentation("Ship the feature", true, true, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Sending work");
        assert!(state.send_hint.is_none());
    }

    #[test]
    fn missing_send_handler_disables_the_control() {
        let state = presentation("Ship the feature", false, false, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Send work unavailable");
    }
}
