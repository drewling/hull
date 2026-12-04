use std::{collections::HashSet, rc::Rc};

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, ElementExt as _, Sizable, h_flex,
    input::{Input, InputEvent, InputState},
    tooltip::{ManagedTooltipExt as _, Tooltip},
};
use hull_runtime::{RouteId, RouteModelDiscovery};
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::model_picker::ModelCatalogSource;
use crate::theme::{ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, spacing};
use gpui_kit::{TestSupportExt, base::CheckboxState};

const PROVIDER_MODEL_ROW_HEIGHT: f32 = 48.0;
const PROVIDER_MODEL_LIST_MAX_HEIGHT: f32 = 3.0 * PROVIDER_MODEL_ROW_HEIGHT + 2.0;
const PROVIDER_MODEL_SAVE_WIDTH: f32 = 144.0;
const PROVIDER_MODEL_FIND_WIDTH: f32 = 126.0;

mod recovery;

pub(super) fn render_connection_list(
    profiles: &ProviderProfiles,
    routes: &[hull_runtime::ProviderRouteSummary],
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let settings = profiles
        .data
        .as_ref()
        .and_then(|data| data.current_route_settings().ok());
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
        let header =
            provider_row_reveal(&row.option.route_id, header, &profiles.scroll, window, cx);
        render_provider_card(profiles, &row.option.route_id, header, cx)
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
                    let header =
                        provider_row_reveal(&route.route_id, header, &profiles.scroll, window, cx);
                    render_provider_card(profiles, &route.route_id, header, cx)
                }),
        )
        .collect::<Vec<_>>();
    let theme = cx.hull_theme();
    crate::components::outlined_surface(div(), theme)
        .w_full()
        .mt(px(spacing::XXS + spacing::XXXS))
        .flex()
        .flex_col()
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .w_full()
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .child(row)
        }))
        .into_any_element()
}

fn provider_row_reveal(
    route: &RouteId,
    header: gpui::AnyElement,
    scroll: &gpui::ScrollHandle,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let state = window.use_keyed_state(
        format!("provider-row-reveal-{}", route.as_str()),
        cx,
        |_, cx| (cx.focus_handle(), Rc::<std::cell::Cell<bool>>::default()),
    );
    let (focus, was_focused) = state.read(cx).clone();
    crate::components::focus_reveal_region(
        crate::components::RevealScroll::BelowToast(scroll.clone()),
        &focus,
        &was_focused,
    )
    .child(header)
    .into_any_element()
}

fn render_provider_card(
    profiles: &ProviderProfiles,
    route: &hull_runtime::RouteId,
    header: gpui::AnyElement,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let page = profiles.model_drafts.get(route);
    let expanded = profiles.model_page.as_ref() == Some(route);
    div()
        .w_full()
        .on_prepaint(|bounds, window, cx| {
            gpui_kit::base::Root::observe_content_obstruction(bounds, false, window, cx);
        })
        .flex()
        .flex_col()
        .child(header)
        .when_some(page.filter(|_| expanded), |card, page| {
            card.child(
                page.render(
                    profiles
                        .model_drafts
                        .values()
                        .any(ModelPage::has_save_failure),
                    &profiles.scroll,
                    cx,
                ),
            )
        })
        .into_any_element()
}

pub(super) struct ModelPage {
    route: RouteId,
    pub(super) name: String,
    pub(super) models: Vec<hull_runtime::ProviderModel>,
    source: Option<ModelCatalogSource>,
    discovered_count: usize,
    discovery_refused: bool,
    pub(super) selected: HashSet<String>,
    pub(super) failed_models: Option<Rc<[String]>>,
    save_retry_cancellation: CancellationToken,
    save_visit_cancellation: CancellationToken,
    refresh_failure: Option<Rc<()>>,
    saving: bool,
    pub(super) default_model: Option<String>,
    search: Entity<InputState>,
    model_scroll: gpui::ScrollHandle,
    save_focus: gpui::FocusHandle,
    save_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    pub(super) loading: bool,
    pub(super) load_error: Option<Rc<str>>,
    pub(super) discovery_retryable: bool,
    discovery_blocked: Option<hull_runtime::CatalogRequestIdentity>,
    model_visit: Rc<()>,
    pub(super) discovery_dismissed: bool,
    discovery_incomplete: bool,
    cancellation: CancellationToken,
    task: Option<Task<()>>,
}

impl ProviderProfiles {
    pub(super) fn credentials_changed(&mut self, base: &RouteId) {
        let settings = self
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok());
        for (route, page) in &mut self.model_drafts {
            let matches = route == base
                || settings.as_ref().is_some_and(|settings| {
                    settings.route_summaries.iter().any(|summary| {
                        &summary.id == route && summary.credential_route.as_ref() == Some(base)
                    })
                });
            if matches {
                page.cancellation.cancel();
                page.loading = false;
                page.discovery_blocked = None;
                page.discovery_retryable = true;
            }
        }
    }

    pub(in crate::settings_view) fn invalidate_model_save_retry(&mut self) {
        if let Some(page) = self
            .model_page
            .as_ref()
            .and_then(|route| self.model_drafts.get_mut(route))
        {
            page.save_retry_cancellation.cancel();
            page.save_visit_cancellation.cancel();
            page.failed_models = None;
        }
    }

    pub(in crate::settings_view) fn open_models(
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
        self.invalidate_model_save_retry();
        if self.model_page.as_ref() == Some(&base) {
            self.model_page = None;
            self.refresh_model_toast(window, cx);
            cx.notify();
            return;
        }
        let current_identity = self.data.as_ref().and_then(|data| {
            crate::runtime_data::RuntimeModelData::new(data.clone(), None)
                .catalog_request_identity(&base)
                .ok()
                .flatten()
        });
        if let Some(page) = self.model_drafts.get_mut(&base) {
            if let (Some(blocked), Some(current)) = (&page.discovery_blocked, &current_identity)
                && blocked != current
            {
                page.discovery_blocked = None;
            }
            page.model_visit = Rc::new(());
            if page.loading {
                page.cancellation.cancel();
                page.loading = false;
            }
            let refresh = !page.has_save_failure()
                && (page.load_error.is_none()
                    || (page.discovery_blocked.is_none() && !page.discovery_retryable));
            self.model_page = Some(base);
            if !refresh {
                self.refresh_model_toast(window, cx);
                cx.notify();
            } else {
                self.find_models(window, cx);
            }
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
                models: routes
                    .iter()
                    .map(|item| hull_runtime::ProviderModel {
                        supported_efforts: Vec::new(),
                        id: item.model.clone(),
                        display_name: None,
                        context_window_tokens: None,
                        max_output_tokens: None,
                        pricing: None,
                    })
                    .collect(),
                source: None,
                discovered_count: 0,
                discovery_refused: false,
                selected: routes
                    .iter()
                    .filter(|item| item.enabled)
                    .map(|item| item.model.clone())
                    .collect(),
                failed_models: None,
                save_retry_cancellation: CancellationToken::new(),
                save_visit_cancellation: CancellationToken::new(),
                refresh_failure: None,
                saving: false,
                default_model: routes
                    .iter()
                    .find(|item| Some(&item.id) == settings.default_route.as_ref())
                    .map(|item| item.model.clone()),
                search,
                model_scroll: gpui::ScrollHandle::new(),
                save_focus: cx.focus_handle(),
                save_was_focused: std::rc::Rc::default(),
                loading: false,
                load_error: None,
                discovery_retryable: true,
                discovery_blocked: None,
                model_visit: Rc::new(()),
                discovery_dismissed: false,
                discovery_incomplete: false,
                cancellation: CancellationToken::new(),
                task: None,
            },
        );
        self.find_models(window, cx);
    }

    fn find_models(&mut self, window: &mut Window, cx: &mut Context<SettingsView>) {
        let (Some(page), Some(data)) = (
            self.model_page
                .as_ref()
                .and_then(|route| self.model_drafts.get_mut(route)),
            self.data.clone(),
        ) else {
            return;
        };
        let data = crate::runtime_data::RuntimeModelData::new(data, None);
        let Some(current) = data.catalog_request_identity(&page.route).ok().flatten() else {
            return;
        };
        if let Some(blocked) = &page.discovery_blocked {
            if current == *blocked {
                return;
            }
            page.discovery_blocked = None;
        }
        page.cancellation.cancel();
        page.cancellation = CancellationToken::new();
        page.loading = true;
        page.load_error = None;
        page.discovery_retryable = true;
        page.discovery_dismissed = false;
        page.discovery_incomplete = false;
        let route = page.route.clone();
        let cancellation = page.cancellation.clone();
        let visit = page.model_visit.clone();
        let window_handle = window.window_handle();
        page.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .discover_route_models(route.clone(), cancellation.clone())
                .await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    let Some(page) = view.provider_profiles.model_drafts.get_mut(&route) else {
                        return;
                    };
                    if cancellation.is_cancelled() || !Rc::ptr_eq(&page.model_visit, &visit) {
                        return;
                    }
                    page.loading = false;
                    let result = result.and_then(|identified| {
                        let current = data.catalog_request_identity(&route)?;
                        if identified.identity.is_none() || identified.identity != current {
                            page.discovery_retryable = current.is_some();
                            return Err("Provider settings changed.".to_owned());
                        }
                        if identified.refused || identified.credential_denied {
                            page.discovery_blocked = identified.identity.clone();
                        }
                        if identified.credential_denied {
                            page.discovery_retryable = false;
                            if page.source == Some(ModelCatalogSource::BuiltIn) {
                                page.source = None;
                                let selected = &page.selected;
                                let default_model = &page.default_model;
                                page.models.retain(|model| {
                                    selected.contains(&model.id)
                                        || default_model.as_ref() == Some(&model.id)
                                });
                            }
                        }
                        Ok(identified)
                    });
                    page.discovery_incomplete = matches!(
                        result.as_ref().map(|identified| &identified.outcome),
                        Ok(RouteModelDiscovery::Incomplete { .. })
                    );
                    match result {
                        Ok(identified) if identified.credential_denied => {
                            page.load_error = Some("Credential access was denied.".into());
                        }
                        Ok(identified) => {
                            page.discovery_refused = identified.refused;
                            match identified.outcome {
                                RouteModelDiscovery::Complete { models }
                                | RouteModelDiscovery::Incomplete { models } => {
                                    page.discovered_count = models.len();
                                    if !page.discovery_incomplete {
                                        let selected = &page.selected;
                                        let default_model = &page.default_model;
                                        page.models.retain(|model| {
                                            selected.contains(&model.id)
                                                || default_model.as_ref() == Some(&model.id)
                                        });
                                    }
                                    page.source = Some(if identified.built_in {
                                        ModelCatalogSource::BuiltIn
                                    } else if identified.cached {
                                        ModelCatalogSource::LastRecorded
                                    } else {
                                        ModelCatalogSource::Live
                                    });
                                    for model in models {
                                        if let Some(existing) = page
                                            .models
                                            .iter_mut()
                                            .find(|saved| saved.id == model.id)
                                        {
                                            *existing = model;
                                        } else {
                                            page.models.push(model);
                                        }
                                    }
                                }
                                RouteModelDiscovery::Failed { reason, retryable } => {
                                    page.load_error = Some(reason.into());
                                    page.discovery_retryable = retryable;
                                }
                            }
                        }
                        Err(_) => {
                            page.load_error = Some("Couldn’t load models.".into());
                        }
                    }
                    let active =
                        view.visible && view.page == crate::settings_view::SettingsPage::Providers;
                    view.provider_profiles
                        .sync_discovery_toast(active, window, cx);
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        self.refresh_model_toast(window, cx);
        cx.notify();
    }
}

impl ModelPage {
    fn has_save_failure(&self) -> bool {
        self.failed_models.is_some() || self.refresh_failure.is_some()
    }

    pub(super) fn render(
        &self,
        has_save_error: bool,
        scroll: &gpui::ScrollHandle,
        cx: &mut Context<SettingsView>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let query = self.search.read(cx).value().to_lowercase();
        let rows = self
            .models
            .iter()
            .filter(|model| {
                model.id.to_lowercase().contains(&query)
                    || crate::model_display::label(&model.id, model.display_name.as_deref())
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|model| {
                let selected = self.selected.contains(&model.id);
                let is_default = self.default_model.as_ref() == Some(&model.id);
                let name = crate::model_display::label(&model.id, model.display_name.as_deref());
                let tooltip = name.clone();
                let id = model.id.clone();
                let label_id = format!("provider-model-label-{id}");
                let row_id = format!("provider-model-row-{id}");
                let route = self.route.clone();
                let weak = cx.weak_entity();
                h_flex()
                    .debug_selector(move || row_id.clone())
                    .w_full()
                    .min_h(px(PROVIDER_MODEL_ROW_HEIGHT))
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .gap(px(spacing::XXXL))
                    .child(
                        div()
                            .id(label_id.clone())
                            .debug_selector(move || label_id.clone())
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(px(BODY_SIZE))
                            .line_height(px(BODY_LINE_HEIGHT))
                            .child(name.clone())
                            .managed_tooltip(move |window, cx| {
                                Tooltip::new(tooltip.clone()).build(window, cx)
                            }),
                    )
                    .when(is_default, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Default"),
                        )
                    })
                    .child(
                        crate::components::checkbox(
                            format!("provider-model-{id}"),
                            if selected || is_default {
                                CheckboxState::Checked
                            } else {
                                CheckboxState::Unchecked
                            },
                            is_default,
                            cx,
                        )
                        .flex_shrink_0()
                        .accessibility_label(name)
                        .on_change(move |state, _, window, cx| {
                            weak.update(cx, |view, cx| {
                                if let Some(page) =
                                    view.provider_profiles.model_drafts.get_mut(&route)
                                {
                                    if state == CheckboxState::Checked {
                                        page.selected.insert(id.clone());
                                    } else {
                                        page.selected.remove(&id);
                                    }
                                    page.save_retry_cancellation.cancel();
                                    page.failed_models = None;
                                }
                                view.provider_profiles.refresh_model_toast(window, cx);
                                cx.notify();
                            })
                            .ok();
                        }),
                    )
            })
            .collect::<Vec<_>>();
        let count = rows.len();
        let status = match (self.load_error.as_ref(), self.source) {
            (Some(reason), _) => format!("Couldn’t fetch the live list ({reason})."),
            (None, Some(ModelCatalogSource::Live)) => {
                let label = if self.discovery_incomplete {
                    "Partial live list"
                } else {
                    "Live list"
                };
                format!("{label}: {} models", self.discovered_count)
            }
            (None, Some(ModelCatalogSource::BuiltIn)) => format!(
                "Couldn’t fetch the live list ({}); showing built-in models.",
                if self.discovery_refused {
                    "access denied"
                } else {
                    "request failed"
                }
            ),
            (None, Some(ModelCatalogSource::LastRecorded)) => {
                let label = if self.discovery_incomplete {
                    "Partial last recorded list"
                } else {
                    "Last recorded list"
                };
                format!("{label}: {} models", self.discovered_count)
            }
            (None, None) => "Choose the models you want to use.".to_owned(),
        };
        let header = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .debug_selector(|| "provider-model-heading".into())
                            .text_size(px(crate::theme::LARGE_BODY_SIZE))
                            .line_height(px(18.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Models"),
                    )
                    .child(
                        div()
                            .debug_selector(|| "provider-model-help".into())
                            .text_size(px(META_SIZE))
                            .line_height(px(16.))
                            .text_color(theme.text_muted)
                            .id("provider-model-status")
                            .role(gpui::Role::Status)
                            .aria_label(status.clone())
                            .test_support()
                            .child(status),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(spacing::SM))
                    .child(
                        crate::components::settings_search_input(
                            Input::new(&self.search).small(),
                            cx,
                        )
                        .aria_label("Search models")
                        .px(px(spacing::XS + spacing::XXXS))
                        .gap(px(spacing::XS + spacing::XXXS))
                        .text_size(px(BODY_SIZE))
                        .flex_1(),
                    )
                    .when(self.loading && (has_save_error || count > 0), |row| {
                        row.child(
                            h_flex()
                                .id("provider-models-loading")
                                .role(gpui::Role::Status)
                                .aria_label("Loading models…")
                                .test_support()
                                .w(px(PROVIDER_MODEL_FIND_WIDTH))
                                .h(px(crate::theme::CONTROL_HEIGHT))
                                .child(crate::hull_spinner::hull_spinner(
                                    crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                                    true,
                                    cx,
                                )),
                        )
                    })
                    .when(
                        !self.loading
                            && (self.load_error.is_none()
                                || (has_save_error && self.discovery_retryable)),
                        |row| {
                            let route = self.route.clone();
                            row.child(
                                crate::components::action_button(
                                    "find-provider-models",
                                    crate::components::ActionVariant::Outline,
                                    crate::components::ActionSize::Default,
                                )
                                .label("Find models")
                                .w(px(PROVIDER_MODEL_FIND_WIDTH))
                                .on_click(cx.listener(
                                    move |view, _, window, cx| {
                                        let profiles = &mut view.provider_profiles;
                                        let has_save_error = profiles
                                            .model_drafts
                                            .values()
                                            .any(ModelPage::has_save_failure);
                                        if profiles.model_page.as_ref() == Some(&route)
                                            && profiles.model_drafts.get(&route).is_some_and(
                                                |page| {
                                                    !page.loading
                                                        && (page.load_error.is_none()
                                                            || (has_save_error
                                                                && page.discovery_retryable))
                                                },
                                            )
                                        {
                                            profiles.find_models(window, cx);
                                        }
                                    },
                                )),
                            )
                        },
                    ),
            );
        let mut page = div()
            .w_full()
            .px(px(spacing::MD))
            .pt(px(spacing::XS))
            .pb(px(spacing::MD))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(header);
        if self.loading && count == 0 && !has_save_error {
            return page
                .child(
                    crate::components::loading_status(
                        "provider-models-loading",
                        "Loading models…",
                        cx,
                    )
                    .test_support(),
                )
                .into_any_element();
        }
        if count == 0 && (self.load_error.is_some() || has_save_error) {
            return page.into_any_element();
        }
        if count == 0 {
            return page
                .child(
                    div()
                        .when(!self.discovery_incomplete, |empty| {
                            empty.mt(px(spacing::SM))
                        })
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No models found. Try another search or Find models."),
                )
                .into_any_element();
        }
        let route = self.route.clone();
        let save = crate::components::action_button(
            format!("save-provider-models-{}", route.as_str()),
            crate::components::ActionVariant::Primary,
            crate::components::ActionSize::Default,
        )
        .label("Save")
        .glass()
        .disabled(self.saving || self.refresh_failure.is_some())
        .w(px(PROVIDER_MODEL_SAVE_WIDTH))
        .on_click(cx.listener(move |view, _, window, cx| {
            view.provider_profiles.save_models(&route, window, cx);
        }));
        page = page
            .child(
                crate::components::outlined_surface(div(), theme)
                    .id("provider-model-list")
                    .debug_selector(|| "provider-model-list".into())
                    .w_full()
                    .max_h(px(PROVIDER_MODEL_LIST_MAX_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&self.model_scroll)
                    .reveal_focused_descendant_vertically()
                    .children(rows),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .track_focus(&self.save_focus)
                    .on_prepaint(crate::components::reveal_focused(
                        scroll.clone(),
                        self.save_focus.clone(),
                        self.save_was_focused.clone(),
                    ))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{count} {}",
                                if count == 1 { "model" } else { "models" }
                            )),
                    )
                    .child(save)
                    .into_any_element(),
            );
        page.into_any_element()
    }
}
