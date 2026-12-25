use gpui::{
    Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, Window,
    div, prelude::*, px,
};
use gpui_component::{
    Disableable as _, h_flex,
    input::{Escape, Input, InputContentType, InputEvent, InputState},
};
use hull_runtime::WebSearchProvider;

use crate::toast_stack::{Notice, ToastWindowExt as _};

struct WebSearchToast;

pub(super) struct WebSearchRow {
    provider: WebSearchProvider,
    input: gpui::Entity<InputState>,
    /// Add key was clicked, so the field is showing.
    open: bool,
    add_focus: gpui::FocusHandle,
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
                match event {
                    InputEvent::PressEnter { .. } => {
                        view.save_web_search_key(index, true, window, cx);
                    }
                    // Save is enabled once something is typed.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            })
            .detach();
            WebSearchRow {
                provider,
                input,
                open: false,
                add_focus: cx.focus_handle(),
                saved: false,
                unavailable: false,
                saving: false,
            }
        })
        .collect()
}

use super::SettingsView;
use crate::components::{
    ActionSize, ActionVariant, action_button, settings_group, settings_page, settings_row_shell,
    settings_row_text, settings_tile,
};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

const KEY_INPUT_WIDTH: f32 = 220.0;

impl SettingsView {
    /// An Add key field left empty closes when its page is left.
    pub(super) fn close_empty_key_fields(&mut self, cx: &gpui::App) {
        for row in &mut self.web_search_keys {
            row.open &= !row.input.read(cx).value().trim().is_empty();
        }
    }

    pub(super) fn refresh_web_search_status(&mut self, cx: &mut Context<Self>) {
        if self.web_search_loaded || self.web_search_task.is_some() {
            return;
        }
        let Some(dir) = self.runtime_data.as_ref().and_then(|data| data.data_dir()) else {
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
                        row.open = false;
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
        let theme = cx.hull_theme();
        settings_group(cx).children(self.web_search_keys.iter().enumerate().map(|(index, row)| {
            let label = row.provider.label();
            let name = row.provider.name();
            let busy = row.saving || self.runtime_data.is_none();
            let adds = if row.unavailable {
                "Couldn’t read the saved key"
            } else if row.provider == hull_runtime::WebSearchProvider::Firecrawl {
                "Free with a limit. A key raises it."
            } else {
                "Used only with your key."
            };
            let button = |id: String| {
                action_button(
                    gpui::SharedString::from(id),
                    ActionVariant::Default,
                    ActionSize::Default,
                )
                .flex_shrink_0()
            };
            let row_element = settings_row_shell()
                .child(
                    settings_tile(cx).child(
                        gpui::svg()
                            .path(format!("search/{label}.svg"))
                            .size(px(crate::theme::ICON_SIZE))
                            .text_color(theme.text),
                    ),
                )
                .child(settings_row_text(name, Some(adds), cx));
            if row.saved {
                let saved = div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Key saved");
                return row_element.child(saved).child(
                    button(format!("remove-web-search-{label}"))
                        .label("Remove")
                        .accessibility_label(format!("Remove {name} key"))
                        .disabled(busy)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.save_web_search_key(index, false, window, cx);
                        })),
                );
            }
            if !row.open {
                return row_element.child(
                    button(format!("add-web-search-{label}"))
                        .label("Add key")
                        .accessibility_label(format!("Add {name} key"))
                        .track_focus(&row.add_focus)
                        .disabled(busy)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if let Some(row) = view.web_search_keys.get_mut(index) {
                                row.open = true;
                                row.input.update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            }
                        })),
                );
            }
            let empty = row.input.read(cx).value().trim().is_empty();
            row_element.child(
                h_flex()
                    .gap(px(spacing::MD))
                    .on_action(cx.listener(move |view, _: &Escape, window, cx| {
                        if let Some(row) = view.web_search_keys.get_mut(index) {
                            row.open = false;
                            row.input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            row.add_focus.focus(window, cx);
                            cx.notify();
                        }
                    }))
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
                        button(format!("save-web-search-{label}"))
                            .label("Save")
                            .accessibility_label(format!("Save {name} key"))
                            .disabled(busy || empty)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.save_web_search_key(index, true, window, cx);
                            })),
                    ),
            )
        }))
    }

    pub(super) fn render_tools(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        settings_page(
            "Web search",
            "Works without a key. Add one to use that service when the model can’t search itself.",
            None,
            cx,
        )
        .child(self.render_web_search(cx))
        .into_any_element()
    }
}
