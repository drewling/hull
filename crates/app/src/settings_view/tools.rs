use gpui::{
    Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _,
    input::{Input, InputContentType, InputEvent, InputState},
};
use hull_runtime::WebSearchProvider;

use crate::toast_stack::{Notice, ToastWindowExt as _};

struct WebSearchToast;

pub(super) struct WebSearchRow {
    provider: WebSearchProvider,
    input: gpui::Entity<InputState>,
    saved: bool,
    unavailable: bool,
    saving: bool,
}

pub(super) fn web_search_rows(
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<WebSearchRow> {
    WebSearchProvider::ALL
        .into_iter()
        .enumerate()
        .map(|(index, provider)| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Paste API key")
                    .masked(true)
            });
            cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.save_web_search_key(index, true, window, cx);
                }
            })
            .detach();
            WebSearchRow {
                provider,
                input,
                saved: false,
                unavailable: false,
                saving: false,
            }
        })
        .collect()
}

use super::SettingsView;
use crate::components::settings_section;
use crate::theme::{
    ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, SETTINGS_ROW_META_LINE_HEIGHT,
    SETTINGS_ROW_TEXT_GAP, spacing,
};

const ROW_MIN_HEIGHT: f32 = 52.0;
const KEY_INPUT_WIDTH: f32 = 220.0;

pub(super) fn tool_group(
    title: &'static str,
    rows: Vec<(String, String)>,
    cx: &gpui::App,
) -> gpui::Div {
    settings_group(
        title,
        rows.into_iter()
            .map(|(title, summary)| settings_row(title, summary, cx)),
        cx,
    )
}

/// A small muted heading over a list of settings rows.
pub(super) fn settings_group(
    title: impl IntoElement,
    rows: impl IntoIterator<Item = gpui::Div>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .pb(px(spacing::XXS))
                .text_size(px(META_SIZE))
                .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(title),
        )
        .children(rows)
}

/// One settings list row: a title over a muted line, with optional trailing controls.
pub(super) fn settings_row(
    title: impl IntoElement,
    meta: impl IntoElement,
    cx: &gpui::App,
) -> gpui::Div {
    settings_row_shell(ROW_MIN_HEIGHT, cx).child(
        settings_row_stack()
            .child(settings_row_title(title, cx))
            .child(settings_row_meta(meta, cx)),
    )
}

/// The bordered row every two-line settings row sits in; controls go after its text stack.
pub(super) fn settings_row_shell(min_height: f32, cx: &gpui::App) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .min_h(px(min_height))
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .py(px(spacing::XS))
        .border_b_1()
        .border_color(cx.hull_theme().border)
}

/// The column holding a row's title and its muted line.
pub(super) fn settings_row_stack() -> gpui::Div {
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(SETTINGS_ROW_TEXT_GAP))
}

pub(super) fn settings_row_title(title: impl IntoElement, cx: &gpui::App) -> gpui::Div {
    div()
        .text_size(px(BODY_SIZE))
        .line_height(px(BODY_LINE_HEIGHT))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(cx.hull_theme().text)
        .child(title)
}

pub(super) fn settings_row_meta(meta: impl IntoElement, cx: &gpui::App) -> gpui::Div {
    div()
        .text_size(px(META_SIZE))
        .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
        .text_color(cx.hull_theme().text_muted)
        .child(meta)
}

impl SettingsView {
    pub(super) fn refresh_web_search_status(&mut self, cx: &mut Context<Self>) {
        if self.web_search_loaded || self.web_search_task.is_some() {
            return;
        }
        let Some(dir) = self.runtime_data.as_ref().and_then(|data| data.data_dir()) else {
            self.web_search_task = None;
            return;
        };
        let dir = dir.to_path_buf();
        self.web_search_task = Some(cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move {
                    WebSearchProvider::ALL
                        .map(|provider| hull_runtime::web_search_key_saved(&dir, provider))
                })
                .await;
            this.update(cx, |view, cx| {
                view.web_search_task = None;
                view.web_search_loaded = true;
                for (row, saved) in view.web_search_keys.iter_mut().zip(saved) {
                    (row.saved, row.unavailable) = match saved {
                        Ok(saved) => (saved, false),
                        Err(error) => {
                            tracing::warn!(%error, provider = row.provider.label(), "could not read web search credential");
                            (false, true)
                        }
                    };
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Saves the pasted key (`save`) or removes the saved one, off the main thread.
    fn save_web_search_key(
        &mut self,
        index: usize,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = self
            .runtime_data
            .as_ref()
            .and_then(|data| data.data_dir())
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        let Some(row) = self.web_search_keys.get_mut(index) else {
            return;
        };
        let key = row.input.read(cx).value().trim().to_owned();
        if row.saving || (save && key.is_empty()) {
            return;
        }
        row.saving = true;
        let (provider, input) = (row.provider, row.input.clone());
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    hull_runtime::save_web_search_key(&dir, provider, save.then_some(key.as_str()))
                })
                .await;
            this.update(cx, |view, cx| {
                if let Some(row) = view.web_search_keys.get_mut(index) {
                    row.saving = false;
                    if result.is_ok() {
                        row.saved = save;
                        row.unavailable = false;
                    }
                }
                cx.notify();
            })
            .ok();
            window_handle
                .update(cx, |_, window, cx| match &result {
                    Ok(()) => {
                        if save {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "web search key not saved");
                        window.push_toast(
                            Notice::error()
                                .id::<WebSearchToast>()
                                .message(format!(
                                    "Couldn’t {} the {} key.",
                                    if save { "save" } else { "remove" },
                                    provider.name()
                                ))
                                .with_dismiss("dismiss-web-search-error"),
                            cx,
                        );
                    }
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_web_search(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(div().w_full().flex().flex_col().children(
                self.web_search_keys.iter().enumerate().map(|(index, row)| {
                    let label = row.provider.label();
                    let name = row.provider.name();
                    let busy = row.saving || self.runtime_data.is_none();
                    let status = if row.unavailable {
                        "Couldn’t read the saved key"
                    } else if row.saved {
                        "Key saved"
                    } else {
                        "No key"
                    };
                    let row_element = settings_row(name, status, cx);
                    if row.saved {
                        return row_element.child(
                            crate::components::action_button(
                                gpui::SharedString::from(format!("remove-web-search-{label}")),
                                crate::components::ActionVariant::Default,
                                crate::components::ActionSize::Small,
                            )
                            .label("Remove")
                            .flex_shrink_0()
                            .accessibility_label(format!("Remove {name} key"))
                            .disabled(busy)
                            .on_click(cx.listener(
                                move |view, _, window, cx| {
                                    view.save_web_search_key(index, false, window, cx);
                                },
                            )),
                        );
                    }
                    row_element
                        .child(
                            div().w(px(KEY_INPUT_WIDTH)).flex_shrink_0().child(
                                crate::components::text_input_state(
                                    Input::new(&row.input)
                                        .w_full()
                                        .aria_label(format!("{name} API key"))
                                        .content_type(InputContentType::Password),
                                    busy,
                                    false,
                                    cx,
                                ),
                            ),
                        )
                        .child(
                            crate::components::action_button(
                                gpui::SharedString::from(format!("save-web-search-{label}")),
                                crate::components::ActionVariant::Default,
                                crate::components::ActionSize::Small,
                            )
                            .label("Save")
                            .flex_shrink_0()
                            .accessibility_label(format!("Save {name} key"))
                            .disabled(busy)
                            .on_click(cx.listener(
                                move |view, _, window, cx| {
                                    view.save_web_search_key(index, true, window, cx);
                                },
                            )),
                        )
                }),
            ))
    }

    pub(super) fn render_tools(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        settings_section(
            "Tools",
            "Hull uses a model’s own web search when it has one. Otherwise it uses the keys below in order, then Firecrawl’s free tier.",
            None,
            self.render_web_search(cx),
            cx,
        )
        .relative()
        .left(px(
            if window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT) {
                spacing::XS
            } else {
                0.0
            },
        ))
        .into_any_element()
    }
}
