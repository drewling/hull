use std::collections::HashSet;

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
};
use hull_runtime::{RouteId, RouteModelDiscovery};
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};

pub(super) struct ModelPage {
    route: RouteId,
    name: String,
    models: Vec<String>,
    selected: HashSet<String>,
    default_model: Option<String>,
    search: Entity<InputState>,
    pub(super) loading: bool,
    pub(super) saving: bool,
    load_error: bool,
    pub(super) save_error: bool,
    cancellation: CancellationToken,
    task: Option<Task<()>>,
}

impl ProviderProfiles {
    pub(super) fn open_models(
        &mut self,
        route: RouteId,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(settings) = self
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok())
        else {
            return;
        };
        let Some(route) = settings
            .route_summaries
            .iter()
            .find(|item| item.id == route)
        else {
            return;
        };
        let base = route
            .credential_route
            .clone()
            .unwrap_or_else(|| route.id.clone());
        let routes: Vec<_> = settings
            .route_summaries
            .iter()
            .filter(|item| item.id == base || item.credential_route.as_ref() == Some(&base))
            .collect();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.model_page = Some(ModelPage {
            route: base,
            name: route.provider_name.to_owned(),
            models: routes.iter().map(|item| item.model.clone()).collect(),
            selected: routes
                .iter()
                .filter(|item| item.enabled)
                .map(|item| item.model.clone())
                .collect(),
            default_model: routes
                .iter()
                .find(|item| Some(&item.id) == settings.default_route.as_ref())
                .map(|item| item.model.clone()),
            search,
            loading: false,
            saving: false,
            load_error: false,
            save_error: false,
            cancellation: CancellationToken::new(),
            task: None,
        });
        self.find_models(cx);
    }

    fn find_models(&mut self, cx: &mut Context<SettingsView>) {
        let (Some(page), Some(data)) = (self.model_page.as_mut(), self.data.clone()) else {
            return;
        };
        page.cancellation.cancel();
        page.cancellation = CancellationToken::new();
        page.loading = true;
        page.load_error = false;
        let route = page.route.clone();
        let cancellation = page.cancellation.clone();
        page.task = Some(cx.spawn(async move |this, cx| {
            let result = crate::runtime_data::RuntimeModelData::new(data, None)
                .discover_route_models(route.clone(), cancellation)
                .await;
            this.update(cx, |view, cx| {
                let Some(page) = view
                    .provider_profiles
                    .model_page
                    .as_mut()
                    .filter(|page| page.route == route)
                else {
                    return;
                };
                page.loading = false;
                match result {
                    Ok(
                        RouteModelDiscovery::Complete { model_ids }
                        | RouteModelDiscovery::Incomplete { model_ids },
                    ) => {
                        for model in model_ids {
                            if !page.models.contains(&model) {
                                page.models.push(model);
                            }
                        }
                    }
                    _ => page.load_error = true,
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn save_models(&mut self, cx: &mut Context<SettingsView>) {
        let Some(page) = self.model_page.as_mut() else {
            return;
        };
        if page.saving {
            return;
        }
        page.saving = true;
        page.save_error = false;
        let route = page.route.clone();
        let mut models: Vec<_> = page.selected.iter().cloned().collect();
        models.sort();
        self.submit_model_save(route, models, cx);
    }

    pub(super) fn submit_model_save(
        &mut self,
        route: RouteId,
        models: Vec<String>,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.model_save_retry = None;
        cx.spawn(async move |this, cx| {
            let result = data
                .save_provider_models(route.clone(), models.clone())
                .await;
            this.update(cx, |view, cx| {
                let profiles = &mut view.provider_profiles;
                if let Some(page) = profiles
                    .model_page
                    .as_mut()
                    .filter(|page| page.route == route)
                {
                    page.saving = false;
                    page.save_error = result.is_err();
                } else if result.is_err() {
                    profiles.model_save_retry = Some((route, models));
                }
                if result.is_ok() {
                    cx.emit(SettingsEvent::ProviderChanged);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl ModelPage {
    pub(super) fn render(&self, cx: &mut Context<SettingsView>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let query = self.search.read(cx).value().to_lowercase();
        let latest = crate::model_display::latest(self.models.iter().map(String::as_str));
        let rows = self
            .models
            .iter()
            .filter(|model| {
                (latest.contains(&model.as_str()) || self.selected.contains(*model))
                    && crate::model_display::name(model)
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|model| {
                let selected = self.selected.contains(model);
                let is_default = self.default_model.as_ref() == Some(model);
                let name = crate::model_display::name(model);
                let id = model.clone();
                h_flex()
                    .w_full()
                    .min_h(px(crate::theme::PROVIDER_MODEL_ROW_HEIGHT))
                    .px(px(spacing::MD))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_1().text_size(px(BODY_SIZE)).child(name.clone()))
                    .when(is_default, |row| {
                        row.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Default"),
                        )
                    })
                    .child(
                        Checkbox::new(format!("provider-model-{id}"))
                            .accessibility_label(name)
                            .checked(selected)
                            .disabled(is_default || self.saving)
                            .on_change(cx.listener(move |view, checked, _, cx| {
                                if let Some(page) = &mut view.provider_profiles.model_page {
                                    if *checked {
                                        page.selected.insert(id.clone());
                                    } else {
                                        page.selected.remove(&id);
                                    }
                                }
                                cx.notify();
                            })),
                    )
            })
            .collect::<Vec<_>>();
        let mut page =
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::MD))
                .child(
                    Button::new("back-to-providers")
                        .label("Back to providers")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Some(page) = view.provider_profiles.model_page.take() {
                                page.cancellation.cancel();
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(self.name.clone()),
                )
                .child(div().text_size(px(BODY_SIZE)).child("Models"))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Choose the models available in Hull."),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(spacing::SM))
                        .child(Input::new(&self.search).flex_1())
                        .child(
                            Button::new("find-provider-models")
                                .label("Find models")
                                .small()
                                .outline()
                                .disabled(self.loading || self.saving)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.provider_profiles.find_models(cx)
                                })),
                        ),
                );
        if self.loading {
            page = page.child("Loading models…");
        }
        if self.load_error {
            page = page.child(crate::components::error_state(
                "provider-model-load-retry",
                "Couldn’t load models.",
                self.loading,
                cx.listener(|view, _, _, cx| view.provider_profiles.find_models(cx)),
                cx,
            ));
        }
        page = page
            .child(
                div()
                    .id("provider-model-list")
                    .w_full()
                    .h(px(crate::theme::PROVIDER_MODEL_LIST_HEIGHT))
                    .overflow_y_scroll()
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .when(rows.is_empty() && !self.loading, |list| {
                        list.child("No models found. Try another search or Find models.")
                    })
                    .children(rows),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "{} selected · Default model stays selected. Change it in Providers first.",
                        self.selected.len()
                    )),
            )
            .child(
                Button::new("save-provider-models")
                    .label("Save")
                    .small()
                    .primary()
                    .w(px(crate::theme::PROVIDER_MODEL_SAVE_WIDTH))
                    .disabled(self.saving || self.loading)
                    .on_click(cx.listener(|view, _, _, cx| view.provider_profiles.save_models(cx))),
            );
        if self.save_error {
            page = page.child(crate::components::error_state(
                "provider-model-save-retry",
                "Couldn’t save model selection.",
                self.saving,
                cx.listener(|view, _, _, cx| view.provider_profiles.save_models(cx)),
                cx,
            ));
        }
        page.into_any_element()
    }
}
