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
use hull_runtime::RouteId;
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::model_catalog;
use crate::theme::{ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, spacing};
use gpui_kit::{TestSupportExt, base::CheckboxState};

const PROVIDER_MODEL_ROW_HEIGHT: f32 = 48.0;
const PROVIDER_MODEL_LIST_MAX_HEIGHT: f32 = 3.0 * PROVIDER_MODEL_ROW_HEIGHT + 2.0;
const PROVIDER_MODEL_SAVE_WIDTH: f32 = 144.0;
const PROVIDER_MODEL_FIND_WIDTH: f32 = 126.0;

pub(super) struct ModelPage {
    route: RouteId,
    pub(super) name: String,
    pub(super) models: Vec<hull_runtime::ProviderModel>,
    /// How many models the last live list held; `None` before the first answer.
    discovered: Option<usize>,
    pub(super) selected: HashSet<String>,
    /// The last save failed; the page shows Retry, which saves the current selection again.
    save_failed: bool,
    saving: bool,
    pub(super) default_model: Option<String>,
    search: Entity<InputState>,
    model_scroll: gpui::ScrollHandle,
    save_focus: gpui::FocusHandle,
    save_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    pub(super) loading: bool,
    pub(super) load_error: Option<Rc<str>>,
    pub(super) discovery_retryable: bool,
    discovery_incomplete: bool,
    cancellation: CancellationToken,
    task: Option<Task<()>>,
}

impl ProviderProfiles {
    pub(super) fn credentials_changed(&mut self, base: &RouteId, cx: &mut Context<SettingsView>) {
        let settings = self
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok());
        let mut refresh_active = false;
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
                page.load_error = None;
                page.discovery_retryable = true;
                refresh_active |= self.model_page.as_ref() == Some(route);
            }
        }
        if refresh_active {
            self.find_models(cx);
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
        if self.model_page.as_ref() == Some(&base) {
            self.model_page = None;
            cx.notify();
            return;
        }
        if let Some(page) = self.model_drafts.get_mut(&base) {
            if page.loading {
                page.cancellation.cancel();
                page.loading = false;
            }
            let refresh = !page.save_failed;
            self.model_page = Some(base);
            if refresh {
                self.find_models(cx);
            }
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
                discovered: None,
                selected: routes
                    .iter()
                    .filter(|item| item.enabled)
                    .map(|item| item.model.clone())
                    .collect(),
                save_failed: false,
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
                discovery_incomplete: false,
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
        let data = crate::runtime_data::RuntimeModelData::new(data, None);
        page.cancellation.cancel();
        page.cancellation = CancellationToken::new();
        page.loading = true;
        page.load_error = None;
        page.discovery_retryable = true;
        page.discovery_incomplete = false;
        let route = page.route.clone();
        let cancellation = page.cancellation.clone();
        page.task = Some(cx.spawn(async move |this, cx| {
            let catalog = model_catalog::live(&data, route.clone(), &cancellation).await;
            this.update(cx, |view, cx| {
                let (Some(catalog), Some(page)) =
                    (catalog, view.provider_profiles.model_drafts.get_mut(&route))
                else {
                    return;
                };
                if cancellation.is_cancelled() {
                    return;
                }
                page.loading = false;
                page.apply_catalog(&catalog);
                if catalog
                    .problem
                    .is_some_and(|problem| problem.sign_in_required)
                    && let Some(row) = view
                        .provider_profiles
                        .rows
                        .iter_mut()
                        .find(|row| row.option.route_id == route)
                {
                    drop(row.observation_task.take());
                    row.status = super::ProfileStatus::SignInRequired;
                    row.feedback = None;
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl ModelPage {
    /// Merges a live list into the saved choices: selected and default models stay listed even
    /// when the provider no longer reports them, unless the list is partial.
    fn apply_catalog(&mut self, catalog: &model_catalog::RouteCatalog) {
        if let Some(problem) = &catalog.problem {
            self.load_error = Some(problem.message.as_str().into());
            self.discovery_retryable = problem.retryable;
            return;
        }
        self.discovery_incomplete = !catalog.complete;
        self.discovered = Some(catalog.models.len());
        if catalog.complete {
            let (selected, default_model) = (&self.selected, &self.default_model);
            self.models.retain(|model| {
                selected.contains(&model.id) || default_model.as_ref() == Some(&model.id)
            });
        }
        for model in &catalog.models {
            match self.models.iter_mut().find(|saved| saved.id == model.id) {
                Some(existing) => *existing = model.clone(),
                None => self.models.push(model.clone()),
            }
        }
    }

    pub(super) fn render(
        &self,
        scroll: &gpui::ScrollHandle,
        cx: &mut Context<SettingsView>,
    ) -> gpui::AnyElement {
        let has_save_error = self.save_failed;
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
                        .on_change(move |state, _, _, cx| {
                            weak.update(cx, |view, cx| {
                                if let Some(page) =
                                    view.provider_profiles.model_drafts.get_mut(&route)
                                {
                                    if state == CheckboxState::Checked {
                                        page.selected.insert(id.clone());
                                    } else {
                                        page.selected.remove(&id);
                                    }
                                    page.save_failed = false;
                                }
                                cx.notify();
                            })
                            .ok();
                        }),
                    )
            })
            .collect::<Vec<_>>();
        let count = rows.len();
        let status = match (self.load_error.as_ref(), self.discovered) {
            (Some(reason), _) => format!("Couldn’t fetch the live list ({reason})."),
            (None, Some(count)) => format!(
                "{}: {count} models",
                if self.discovery_incomplete {
                    "Partial live list"
                } else {
                    "Live list"
                }
            ),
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
                                    crate::components::ActionVariant::Default,
                                    crate::components::ActionSize::Default,
                                )
                                .label("Find models")
                                .w(px(PROVIDER_MODEL_FIND_WIDTH))
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        let profiles = &mut view.provider_profiles;
                                        if profiles.model_page.as_ref() == Some(&route)
                                            && profiles.model_drafts.get(&route).is_some_and(
                                                |page| {
                                                    let has_save_error = page.save_failed;
                                                    !page.loading
                                                        && (page.load_error.is_none()
                                                            || (has_save_error
                                                                && page.discovery_retryable))
                                                },
                                            )
                                        {
                                            profiles.find_models(cx);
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
        .disabled(self.saving)
        .w(px(PROVIDER_MODEL_SAVE_WIDTH))
        .on_click(cx.listener(move |view, _, _, cx| {
            view.provider_profiles.save_models(&route, cx);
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

impl ProviderProfiles {
    /// Under the list: a failed model list or a failed save, each with its own Retry.
    pub(super) fn model_content_recovery(
        &self,
        cx: &mut Context<SettingsView>,
    ) -> Option<gpui::AnyElement> {
        let page = self
            .model_page
            .as_ref()
            .and_then(|route| self.model_drafts.get(route))?;
        let route = page.route.clone();
        let on_providers = |view: &SettingsView| {
            view.visible && view.page == crate::settings_view::SettingsPage::Providers
        };
        if page.save_failed {
            return Some(
                crate::components::error_state(
                    "provider-model-content-retry",
                    format!("Couldn’t save {} models.", page.name),
                    false,
                    cx.listener(move |view, _, _, cx| {
                        if on_providers(view) {
                            view.provider_profiles.save_models(&route, cx);
                        }
                    }),
                    cx,
                )
                .into_any_element(),
            );
        }
        if page.load_error.is_none() || !page.discovery_retryable {
            return None;
        }
        Some(
            crate::components::action_button(
                "provider-model-content-retry",
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Small,
            )
            .label("Retry model discovery")
            .on_click(cx.listener(move |view, _, _, cx| {
                if on_providers(view) {
                    view.provider_profiles.find_models(cx);
                }
            }))
            .into_any_element(),
        )
    }

    pub(super) fn save_models(&mut self, route: &RouteId, cx: &mut Context<SettingsView>) {
        let (Some(data), Some(page)) = (self.data.clone(), self.model_drafts.get_mut(route)) else {
            return;
        };
        if self.model_page.as_ref() != Some(route) || page.saving {
            return;
        }
        page.saving = true;
        page.save_failed = false;
        let mut models: Vec<_> = page.selected.iter().cloned().collect();
        models.sort();
        let route = route.clone();
        cx.spawn(async move |this, cx| {
            let result = data.save_provider_models(route.clone(), models).await;
            this.update(cx, |view, cx| {
                let profiles = &mut view.provider_profiles;
                if !profiles
                    .data
                    .as_ref()
                    .is_some_and(|now| now.same_host(&data))
                {
                    return;
                }
                if let Some(page) = profiles.model_drafts.get_mut(&route) {
                    page.saving = false;
                    page.save_failed = result.is_err();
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
