//! Read-only, current prompt assembly for a single seat.

#[cfg(test)]
#[path = "context_inspector_tests.rs"]
mod tests;

use gpui::{
    ClipboardItem, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Render,
    ScrollHandle, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    IconName, Sizable,
    button::{Button, ButtonVariants},
    scroll::{Scrollbar, ScrollbarMode},
};
use hull_runtime::{PromptContextLayer, PromptContextSnapshot, PromptLayerKind, TokenMeasurement};

use super::SeatViewTarget;
use crate::{
    components as list_state,
    shell::runtime_data::RuntimeProjectData,
    theme::{self, BODY_SIZE, META_SIZE, Theme, spacing},
};

enum PreviewState {
    Loading,
    Ready(PromptContextSnapshot),
    Failed(String),
}

pub(super) struct ContextInspector {
    data: RuntimeProjectData,
    target: SeatViewTarget,
    state: PreviewState,
    selected: Option<usize>,
    expanded: Option<usize>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    theme: Theme,
    load_task: Option<Task<()>>,
}

impl EventEmitter<DismissEvent> for ContextInspector {}
impl Focusable for ContextInspector {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ContextInspector {
    pub(super) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            data,
            target,
            state: PreviewState::Loading,
            selected: None,
            expanded: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            theme: *theme,
            load_task: None,
        }
    }

    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        self.state = PreviewState::Loading;
        self.selected = None;
        self.expanded = None;
        let data = self.data.clone();
        let seat = self.target.seat;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_prompt_context(seat).await;
            let _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(snapshot) => {
                        this.selected = (!snapshot.layers.is_empty()).then_some(0);
                        PreviewState::Ready(snapshot)
                    }
                    Err(error) => PreviewState::Failed(match error {
                        crate::shell::runtime_data::ProjectLoadError::Runtime(error) => {
                            error.to_string()
                        }
                        error => error.to_string(),
                    }),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "escape" && !self.focus.is_focused(window) {
            return;
        }
        let len = match &self.state {
            PreviewState::Ready(snapshot) => snapshot.layers.len(),
            _ => 0,
        };
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(DismissEvent),
            "up" | "down" => {
                self.selected = crate::list_nav::step_clamped(
                    self.selected,
                    len,
                    if event.keystroke.key == "up" { -1 } else { 1 },
                );
                if let Some(index) = self.selected {
                    self.scroll.scroll_to_item(index);
                }
            }
            "right" | "enter" => self.expanded = self.selected,
            "left" => self.expanded = None,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn layer_row(
        &self,
        index: usize,
        layer: &PromptContextLayer,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let selected = self.selected == Some(index);
        let expanded = self.expanded == Some(index);
        let origin = layer
            .source
            .as_ref()
            .map_or_else(|| "built in".to_owned(), |path| path.display().to_string());
        let row = self
            .theme
            .list_row(div().id(("prompt-layer", index)), selected)
            .px(px(spacing::SM))
            .py(px(spacing::SM))
            .border_1()
            .border_color(if selected && self.focus.is_focused(window) {
                self.theme.focus
            } else {
                self.theme.surface
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.selected = Some(index);
                this.expanded = if this.expanded == Some(index) {
                    None
                } else {
                    Some(index)
                };
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .gap(px(spacing::SM))
                    .justify_between()
                    .child(div().flex_1().min_w_0().child(layer_name(layer.kind)))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(self.theme.text_muted)
                            .child("Not counted yet"),
                    ),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child(origin),
            )
            .when(layer.truncated, |row| {
                row.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(self.theme.status_waiting)
                        .child("Truncated at 32 KiB combined instruction limit"),
                )
            });
        let mut content = div().w_full().min_w_0().child(row);
        if expanded {
            let TokenMeasurement::Unavailable { reason } = &layer.token_measurement;
            let text = layer.content.clone();
            content = content.child(
                div()
                    .px(px(spacing::SM))
                    .pb(px(spacing::SM))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(self.theme.text_muted)
                            .child(reason.clone()),
                    )
                    .child(
                        Button::new(("copy-prompt-layer", index))
                            .label("Copy")
                            .small()
                            .ghost()
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                    )
                    .child(
                        div()
                            .id(("prompt-layer-content", index))
                            .w_full()
                            .overflow_x_scroll()
                            .font_family("monospace")
                            .text_size(px(META_SIZE))
                            .child(layer.content.clone()),
                    ),
            );
        }
        content.into_any_element()
    }
}

impl super::SeatView {
    fn ensure_context_inspector(
        &mut self,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<ContextInspector> {
        if let Some(panel) = &self.context_inspector {
            return panel.clone();
        }
        let panel =
            cx.new(|cx| ContextInspector::new(self.data.clone(), self.target, &self.theme, cx));
        self.context_inspector = Some(panel.clone());
        panel
    }

    pub(super) fn open_prompt_context(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let panel = self.ensure_context_inspector(cx);
        panel.update(cx, ContextInspector::load);
        self.context_open = true;
        cx.notify();
    }

    pub(super) fn render_prompt_context(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let panel = self.ensure_context_inspector(cx);
        panel.update(cx, |panel, _| panel.theme = self.theme);
        let focus = panel.focus_handle(cx);
        let view = cx.entity().downgrade();
        gpui_component::popover::Popover::new("seat-context-popover")
            .appearance(false)
            .anchor(gpui::Anchor::BottomRight)
            .track_focus(&focus)
            .open(self.context_open)
            .trigger(
                Button::new("seat-prompt-context")
                    .label("Context")
                    .small()
                    .ghost()
                    .tooltip("Inspect prompt context without sending a message"),
            )
            .content(move |_, window, cx| {
                let popover = cx.entity().downgrade();
                window
                    .subscribe(&panel, cx, move |_, _: &DismissEvent, window, cx| {
                        if let Some(popover) = popover.upgrade() {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        }
                    })
                    .detach();
                panel.clone()
            })
            .on_open_change(move |open, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if *open {
                        view.open_prompt_context(window, cx);
                    } else {
                        view.context_open = false;
                        view.editor.focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }
                });
            })
    }
}

pub(super) fn with_context_control(
    context: impl IntoElement,
    composer: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(theme::COMPOSER_MAX_WIDTH))
        .gap(px(spacing::MD))
        .child(div().flex().justify_end().child(context))
        .child(composer)
}

fn layer_name(kind: PromptLayerKind) -> &'static str {
    match kind {
        PromptLayerKind::Base => "Base instructions",
        PromptLayerKind::Seat => "Seat instructions",
        PromptLayerKind::Skills => "Skills",
        PromptLayerKind::GlobalInstructions => "Global instructions",
        PromptLayerKind::ProjectInstructions => "Project instructions",
        PromptLayerKind::Environment => "Environment",
    }
}

impl ContextInspector {
    fn body(&self, window: &Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        match &self.state {
            PreviewState::Loading => {
                vec![
                    list_state::loading_state("Assembling preview", &self.theme).into_any_element(),
                ]
            }
            PreviewState::Failed(error) => vec![
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_color(self.theme.status_error)
                            .child("Could not assemble preview"),
                    )
                    .child(div().text_color(self.theme.text_muted).child(error.clone()))
                    .child(
                        div().flex().child(
                            Button::new("retry-context")
                                .label("Retry")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.load(cx);
                                })),
                        ),
                    )
                    .into_any_element(),
            ],
            PreviewState::Ready(snapshot) if snapshot.layers.is_empty() => vec![
                list_state::empty_state(
                    IconName::Info,
                    "No prompt layers",
                    "This preview returned no layers.",
                    &self.theme,
                )
                .into_any_element(),
            ],
            PreviewState::Ready(snapshot) => {
                let mut rows: Vec<_> = snapshot
                    .layers
                    .iter()
                    .enumerate()
                    .map(|(index, layer)| self.layer_row(index, layer, window, cx))
                    .collect();
                rows.push(
                    div()
                        .px(px(spacing::SM))
                        .text_size(px(META_SIZE))
                        .text_color(self.theme.text_muted)
                        .children(
                            snapshot
                                .diagnostics
                                .iter()
                                .map(|note| div().py(px(spacing::XS)).child(note.clone())),
                        )
                        .into_any_element(),
                );
                rows
            }
        }
    }
}

impl Render for ContextInspector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = (f32::from(window.viewport_size().width) - spacing::LG * 2.)
            .min(theme::COMPOSER_MAX_WIDTH);
        let height = (f32::from(window.viewport_size().height) - spacing::LG * 2.)
            .min(theme::CONTEXT_PREVIEW_MAX_HEIGHT);
        let body = self.body(window, cx);
        div()
            .id("seat-context-preview")
            .debug_selector(|| "seat-context-preview".to_owned())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .p(px(spacing::SM))
            .bg(self.theme.surface)
            .text_color(self.theme.text)
            .text_size(px(BODY_SIZE))
            .border_1()
            .border_color(self.theme.border)
            .rounded(px(theme::SURFACE_RADIUS))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child("Prompt context")
                    .child(
                        Button::new("close-context")
                            .label("Close")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    ),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("Preview. Assembled now, may differ from what is sent."),
            )
            .child(
                div()
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .child(
                        div()
                            .id("prompt-layers")
                            .debug_selector(|| "prompt-layers".to_owned())
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .pr(px(spacing::MD))
                            .children(body),
                    )
                    .child(Scrollbar::vertical(&self.scroll).mode(ScrollbarMode::Always)),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("Token counts are not available yet."),
            )
    }
}
