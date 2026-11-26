use std::collections::HashSet;

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
};
use hull_runtime::{RouteId, RouteModelDiscovery};
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};
use gpui_kit::{TestSupportExt, assets::IconName};

pub(super) fn render_connection_list(
    profiles: &ProviderProfiles,
    routes: &[hull_runtime::ProviderRouteSummary],
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let settings = profiles
        .data
        .as_ref()
        .and_then(|data| data.current_route_settings().ok());
    let failed = profiles
        .model_page
        .as_ref()
        .filter(|route| {
            profiles
                .model_drafts
                .get(*route)
                .is_some_and(|page| page.save_error)
        })
        .or_else(|| {
            profiles
                .model_drafts
                .iter()
                .filter(|(_, page)| page.save_error)
                .map(|(route, _)| route)
                .min_by_key(|route| route.as_str())
        });
    let rows = [
        hull_runtime::auth::AuthProvider::OpenAi,
        hull_runtime::auth::AuthProvider::Anthropic,
    ]
    .into_iter()
    .flat_map(|provider| {
        profiles
            .rows
            .iter()
            .enumerate()
            .filter(move |(_, row)| row.option.provider == provider)
    })
    .map(|(index, row)| {
        let header = super::rows::render_profile_row(
            index,
            row,
            profiles.model_page.as_ref() == Some(&row.option.route_id),
            cx,
        );
        render_provider_card(profiles, &row.option.route_id, header, failed, cx)
    })
    .collect::<Vec<_>>();
    let rows = rows
        .into_iter()
        .chain(
            routes
                .iter()
                .filter(|route| {
                    route.credential_mode != hull_runtime::ProviderRouteCredentialMode::Subscription
                })
                .filter(|route| {
                    settings.as_ref().is_none_or(|settings| {
                        settings
                            .route_summaries
                            .iter()
                            .find(|summary| summary.id == route.route_id)
                            .is_none_or(|summary| summary.credential_route.is_none())
                    })
                })
                .enumerate()
                .map(|(index, route)| {
                    let header = super::rows::render_saved_route_row(
                        index,
                        route,
                        profiles.model_page.as_ref() == Some(&route.route_id),
                        cx,
                    );
                    render_provider_card(profiles, &route.route_id, header, failed, cx)
                }),
        )
        .collect::<Vec<_>>();
    div()
        .w_full()
        .mt(px(spacing::ICON_GAP))
        .flex()
        .flex_col()
        .gap(px(spacing::XL))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::SM))
                .children(rows),
        )
        .into_any_element()
}

fn render_provider_card(
    profiles: &ProviderProfiles,
    route: &hull_runtime::RouteId,
    header: gpui::AnyElement,
    failed: Option<&hull_runtime::RouteId>,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let page = profiles.model_drafts.get(route);
    let expanded = profiles.model_page.as_ref() == Some(route);
    let show_error = failed == Some(route);
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .child(header)
        .when_some(page, |card, page| {
            if expanded {
                card.child(page.render(show_error, cx))
            } else if show_error {
                card.child(
                    div()
                        .px(px(spacing::MD))
                        .pb(px(spacing::SM))
                        .child(page.render_save_error(cx)),
                )
            } else {
                card
            }
        })
        .into_any_element()
}

pub(super) struct ModelPage {
    route: RouteId,
    pub(super) name: String,
    pub(super) models: Vec<String>,
    pub(super) selected: HashSet<String>,
    pub(super) save_error: bool,
    pub(super) default_model: Option<String>,
    search: Entity<InputState>,
    pub(super) loading: bool,
    load_error: bool,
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
        self.sync_model_defaults(&settings);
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
        if self.model_page.as_ref() == Some(&base) {
            self.model_page = None;
            cx.notify();
            return;
        }
        if self.model_drafts.contains_key(&base) {
            self.model_page = Some(base);
            cx.notify();
            return;
        }
        let routes: Vec<_> = settings
            .route_summaries
            .iter()
            .filter(|item| item.id == base || item.credential_route.as_ref() == Some(&base))
            .collect();
        let name = self
            .route_management
            .routes()
            .and_then(|routes| routes.iter().find(|item| item.route_id == base))
            .map_or_else(
                || route.provider_name.to_owned(),
                |item| item.display_name.clone(),
            );
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.model_page = Some(base.clone());
        self.model_drafts.insert(
            base.clone(),
            ModelPage {
                route: base,
                name,
                models: routes.iter().map(|item| item.model.clone()).collect(),
                selected: routes
                    .iter()
                    .filter(|item| item.enabled)
                    .map(|item| item.model.clone())
                    .collect(),
                save_error: false,
                default_model: routes
                    .iter()
                    .find(|item| Some(&item.id) == settings.default_route.as_ref())
                    .map(|item| item.model.clone()),
                search,
                loading: false,
                load_error: false,
                cancellation: CancellationToken::new(),
                task: None,
            },
        );
        self.find_models(cx);
    }

    fn find_models(&mut self, cx: &mut Context<SettingsView>) {
        let (Some(page), Some(data)) = (
            self.model_page
                .as_ref()
                .and_then(|route| self.model_drafts.get_mut(route)),
            self.data.clone(),
        ) else {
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
                let Some(page) = view.provider_profiles.model_drafts.get_mut(&route) else {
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
        let Some(route) = self.model_page.clone() else {
            return;
        };
        self.submit_model_save(route, cx);
    }

    pub(super) fn submit_model_save(&mut self, route: RouteId, cx: &mut Context<SettingsView>) {
        let (Some(data), Some(page)) = (self.data.clone(), self.model_drafts.get_mut(&route))
        else {
            return;
        };
        let mut models: Vec<_> = page.selected.iter().cloned().collect();
        models.sort();
        page.save_error = false;
        let data_dir = data.data_dir().map(std::path::Path::to_path_buf);
        cx.spawn(async move |this, cx| {
            let result = data.save_provider_models(route.clone(), models).await;
            this.update(cx, |view, cx| {
                let profiles = &mut view.provider_profiles;
                if profiles.data.as_ref().and_then(|data| data.data_dir()) != data_dir.as_deref() {
                    return;
                }
                if result.is_err() {
                    if let Some(page) = profiles.model_drafts.get_mut(&route) {
                        page.save_error = true;
                    }
                } else {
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
    pub(super) fn render(
        &self,
        show_error: bool,
        cx: &mut Context<SettingsView>,
    ) -> gpui::AnyElement {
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
                let route = self.route.clone();
                h_flex()
                    .w_full()
                    .min_h(px(crate::theme::PROVIDER_MODEL_ROW_HEIGHT))
                    .px(px(spacing::MD))
                    .gap(px(spacing::XXXL))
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
                            .disabled(is_default)
                            .on_change(cx.listener(move |view, checked, _, cx| {
                                if let Some(page) =
                                    view.provider_profiles.model_drafts.get_mut(&route)
                                {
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
        let count = rows.len();
        let mut page = div()
            .w_full()
            .px(px(spacing::MD))
            .pt(px(spacing::MD))
            .pb(px(spacing::MD))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(crate::theme::PROVIDER_MODEL_HEADING_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Models"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Choose the models you want to use."),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(spacing::SM))
                    .child(
                        Input::new(&self.search)
                            .small()
                            .h(px(crate::theme::CONTROL_HEIGHT))
                            .prefix(Icon::new(IconName::Search).small())
                            .flex_1(),
                    )
                    .when(self.loading && show_error, |row| {
                        row.child(
                            h_flex()
                                .w(px(crate::theme::PROVIDER_MODEL_FIND_WIDTH))
                                .h(px(crate::theme::CONTROL_HEIGHT))
                                .child(crate::hull_spinner::hull_spinner(
                                    crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                                    true,
                                    cx,
                                )),
                        )
                    })
                    .when(!self.loading && (!self.load_error || show_error), |row| {
                        row.child(
                            Button::new("find-provider-models")
                                .label("Find models")
                                .small()
                                .w(px(crate::theme::PROVIDER_MODEL_FIND_WIDTH))
                                .h(px(crate::theme::CONTROL_HEIGHT))
                                .outline()
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.provider_profiles.find_models(cx)
                                })),
                        )
                    }),
            );
        if show_error && (self.loading || self.load_error || rows.is_empty()) {
            return page.child(self.render_save_error(cx)).into_any_element();
        }
        if self.loading {
            return page
                .child(
                    h_flex()
                        .mt(px(spacing::SM))
                        .gap(px(spacing::XS))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child(crate::hull_spinner::hull_spinner(
                            crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                            true,
                            cx,
                        ))
                        .child("Loading models…"),
                )
                .into_any_element();
        }
        if self.load_error {
            return page
                .child(
                    div()
                        .mt(px(spacing::SM))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(spacing::XS))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.status_error)
                        .child("Couldn’t load models.")
                        .child(
                            Button::new("provider-model-load-retry")
                                .label("Retry")
                                .small()
                                .primary()
                                .bg(theme.accent)
                                .text_color(theme.on_accent)
                                .w(px(crate::theme::PROVIDER_MODEL_SAVE_WIDTH))
                                .h(px(crate::theme::CONTROL_HEIGHT))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.provider_profiles.find_models(cx)
                                })),
                        ),
                )
                .into_any_element();
        }
        if rows.is_empty() {
            return page
                .child(
                    div()
                        .mt(px(spacing::SM))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No models found. Try another search or Find models."),
                )
                .into_any_element();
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
                    .children(rows),
            )
            .child(if show_error {
                self.render_save_error(cx)
            } else {
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!("{count} models")),
                    )
                    .child(
                        Button::new("save-provider-models")
                            .label("Save")
                            .small()
                            .primary()
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            .w(px(crate::theme::PROVIDER_MODEL_SAVE_WIDTH))
                            .h(px(crate::theme::CONTROL_HEIGHT))
                            .on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.provider_profiles.save_models(cx)
                                }),
                            ),
                    )
                    .into_any_element()
            });
        page.into_any_element()
    }

    pub(super) fn render_save_error(&self, cx: &mut Context<SettingsView>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let route = self.route.clone();
        let message = format!("Couldn’t save {} model selection.", self.name);
        h_flex()
            .w_full()
            .items_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .id("provider-model-save-error")
                    .flex_1()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.status_error)
                    .role(gpui::Role::Label)
                    .aria_label(message.clone())
                    .child(message)
                    .test_support(),
            )
            .child(
                Button::new("provider-model-save-retry")
                    .label("Retry")
                    .small()
                    .primary()
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
                    .w(px(crate::theme::PROVIDER_MODEL_SAVE_WIDTH))
                    .h(px(crate::theme::CONTROL_HEIGHT))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.provider_profiles.submit_model_save(route.clone(), cx)
                    })),
            )
            .into_any_element()
    }
}
