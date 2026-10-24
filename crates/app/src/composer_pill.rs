use std::rc::Rc;

use gpui::{App, ClickEvent, Entity, RenderOnce, Styled, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{Textarea, TextareaState},
};

use crate::theme::Theme;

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
    pub send: Option<Listener>,
    pub retry: Option<Listener>,
    pub key_down: Option<KeyListener>,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
#[derive(IntoElement)]
pub(crate) struct ComposerPill {
    props: ComposerPillProps,
    handlers: ComposerPillHandlers,
}

impl ComposerPill {
    pub(crate) fn new(props: ComposerPillProps) -> Self {
        Self {
            props,
            handlers: ComposerPillHandlers::default(),
        }
    }

    pub(crate) fn handlers(mut self, handlers: ComposerPillHandlers) -> Self {
        self.handlers = handlers;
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

    fn toolbar(&self, theme: &Theme, ask_is_empty: bool) -> gpui::AnyElement {
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let model_handler = self
            .props
            .model_picker_enabled
            .then(|| self.handlers.model.clone())
            .flatten();
        let send_fill = if ask_is_empty {
            theme.selected
        } else {
            theme.accent
        };
        let send_text = if ask_is_empty {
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
                Button::new(id("send"))
                    .accessibility_id(id("send"))
                    .accessibility_label(if self.props.sending {
                        "Sending work"
                    } else {
                        "Send work"
                    })
                    .icon(if self.props.sending {
                        IconName::LoaderCircle
                    } else {
                        IconName::ArrowUp
                    })
                    .size(px(28.))
                    .rounded_full()
                    .bg(send_fill)
                    .text_color(send_text)
                    .disabled(self.props.sending || self.handlers.send.is_none())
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
        let lines = ask
            .lines()
            .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
            .sum::<usize>()
            .max(1)
            .clamp(MIN_LINES, MAX_LINES);
        let editor_height = px(std::iter::repeat_n(LINE_HEIGHT, lines).sum::<f32>() + 4.0);
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let toolbar = self.toolbar(&theme, ask.trim().is_empty());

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
                    .bordered(false)
                    .h(editor_height)
                    .w_full()
                    .text_size(px(14.))
                    .text_color(theme.text)
                    .accessibility_id(id("input"))
                    .aria_label("Describe the work"),
            )
            .child(toolbar);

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
