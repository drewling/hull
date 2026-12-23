//! The models of one provider: the live list with a checkbox each. A toggle saves at once.
use std::collections::HashSet;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    Task, div, prelude::FluentBuilder, px,
};
use gpui_component::{ElementExt as _, h_flex};
use hull_runtime::{HostProviderRouteSettings, ProviderModel, RouteId};
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::model_catalog;
use crate::theme::{ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, spacing};
use gpui_kit::base::CheckboxState;

const ROW_HEIGHT: f32 = 40.0;
const LIST_MAX_HEIGHT: f32 = 5.0 * ROW_HEIGHT + 2.0;

struct ModelFocus {
    model: String,
    handle: gpui::FocusHandle,
    list: gpui::ScrollHandle,
    row_revealed: std::rc::Rc<std::cell::Cell<bool>>,
    list_revealed: std::rc::Rc<std::cell::Cell<bool>>,
}

impl SettingsView {
    pub(crate) fn open_provider_model(
        &mut self,
        action: &crate::seat_view::OpenProviderModelSettings,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.select_page(crate::settings_view::SettingsPage::Providers, cx);
        self.focus_page_entry(window, cx);
        let route = RouteId::from(action.route.as_str());
        let profiles = &mut self.provider_profiles;
        if profiles.model_page.as_ref() != Some(&route) {
            profiles.open_models(route.clone(), cx);
        } else {
            profiles.find_models(&route, cx);
        }
        if let Some(page) = profiles.model_drafts.get_mut(&route) {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            page.focus = Some(ModelFocus {
                model: action.model.clone(),
                handle,
                list: gpui::ScrollHandle::new(),
                row_revealed: Default::default(),
                list_revealed: Default::default(),
            });
        }
        cx.notify();
    }
}

pub(super) struct ModelPage {
    focus: Option<ModelFocus>,
    route: RouteId,
    /// The live list, plus any chosen or default model the provider did not report.
    models: Vec<ProviderModel>,
    selected: HashSet<String>,
    default_model: Option<String>,
    saving: bool,
    loading: bool,
    error: Option<String>,
    cancellation: CancellationToken,
    task: Option<Task<()>>,
}

fn saved_model(id: &str) -> ProviderModel {
    ProviderModel {
        speeds: Vec::new(),
        accepts_images: None,
        supported_efforts: Vec::new(),
        id: id.to_owned(),
        display_name: None,
        context_window_tokens: None,
        max_output_tokens: None,
        pricing: None,
    }
}

impl ModelPage {
    fn new(route: RouteId, settings: &HostProviderRouteSettings) -> Self {
        let mut page = Self {
            focus: None,
            models: Vec::new(),
            selected: HashSet::new(),
            default_model: None,
            saving: false,
            loading: false,
            error: None,
            cancellation: CancellationToken::new(),
            task: None,
            route,
        };
        let saved: Vec<_> = page
            .routes(settings)
            .map(|item| (item.model.clone(), item.enabled))
            .collect();
        for (model, enabled) in saved {
            page.models.push(saved_model(&model));
            if enabled {
                page.selected.insert(model);
            }
        }
        page.sync_default(settings);
        page
    }

    fn routes<'a>(
        &self,
        settings: &'a HostProviderRouteSettings,
    ) -> impl Iterator<Item = &'a hull_runtime::ConfiguredRouteSummary> {
        let base = self.route.clone();
        settings
            .route_summaries
            .iter()
            .filter(move |item| item.id == base || item.credential_route.as_ref() == Some(&base))
    }

    /// The host default model of this provider stays chosen and listed.
    pub(super) fn sync_default(&mut self, settings: &HostProviderRouteSettings) {
        let default_model = self
            .routes(settings)
            .find(|item| Some(&item.id) == settings.default_route.as_ref())
            .map(|item| item.model.clone());
        self.default_model = default_model;
        if let Some(model) = self.default_model.clone() {
            if !self.models.iter().any(|item| item.id == model) {
                self.models.push(saved_model(&model));
            }
            self.selected.insert(model);
        }
    }

    fn apply_live(&mut self, live: Vec<ProviderModel>) {
        let kept =
            |id: &String| self.selected.contains(id) || self.default_model.as_ref() == Some(id);
        let mut models = live;
        for saved in &self.models {
            if kept(&saved.id) && !models.iter().any(|item| item.id == saved.id) {
                models.push(saved.clone());
            }
        }
        self.models = models;
    }

    pub(super) fn render(
        &self,
        outer: &gpui::ScrollHandle,
        cx: &mut Context<SettingsView>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let route = self.route.clone();
        let rows = self.models.iter().map(|model| {
            let name = crate::model_display::label(&model.id, model.display_name.as_deref());
            let is_default = self.default_model.as_ref() == Some(&model.id);
            let (id, route) = (model.id.clone(), route.clone());
            let weak = cx.weak_entity();
            let focus = self.focus.as_ref().filter(|target| target.model == id);
            h_flex()
                .when_some(focus, |row, focus| {
                    row.on_prepaint(crate::components::reveal_focused(
                        focus.list.clone(),
                        focus.handle.clone(),
                        focus.row_revealed.clone(),
                    ))
                })
                .w_full()
                .min_h(px(ROW_HEIGHT))
                .px(px(spacing::MD))
                .py(px(spacing::XS))
                .gap(px(spacing::XL))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(BODY_SIZE))
                        .line_height(px(BODY_LINE_HEIGHT))
                        .child(name.clone()),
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
                        if is_default || self.selected.contains(&id) {
                            CheckboxState::Checked
                        } else {
                            CheckboxState::Unchecked
                        },
                        is_default || self.saving,
                        cx,
                    )
                    .flex_shrink_0()
                    .when_some(focus, |checkbox, focus| checkbox.track_focus(&focus.handle))
                    .accessibility_label(name)
                    .on_change(move |state, _, _, cx| {
                        weak.update(cx, |view, cx| {
                            let on = state == CheckboxState::Checked;
                            view.provider_profiles.toggle_model(&route, &id, on, cx);
                        })
                        .ok();
                    }),
                )
        });
        let mut page = div()
            .w_full()
            .px(px(spacing::MD))
            .pt(px(spacing::XS))
            .pb(px(spacing::MD))
            .flex()
            .flex_col()
            .gap(px(spacing::SM));
        if let Some(error) = &self.error {
            let route = self.route.clone();
            page = page.child(crate::components::error_state(
                "provider-model-retry",
                error.clone(),
                self.loading || self.saving,
                cx.listener(move |view, _, _, cx| view.provider_profiles.find_models(&route, cx)),
                cx,
            ));
        } else if self.loading && self.models.is_empty() {
            page = page.child(crate::components::loading_status(
                "provider-models-loading",
                "Loading models…",
                cx,
            ));
        }
        page.child(
            crate::components::outlined_surface(div(), theme)
                .id("provider-model-list")
                .w_full()
                .max_h(px(LIST_MAX_HEIGHT))
                .when_some(self.focus.as_ref(), |list, focus| {
                    list.track_scroll(&focus.list)
                        .on_prepaint(crate::components::reveal_focused(
                            crate::components::RevealScroll::BelowToast(outer.clone()),
                            focus.handle.clone(),
                            focus.list_revealed.clone(),
                        ))
                })
                .overflow_y_scroll()
                .children(rows),
        )
        .into_any_element()
    }
}

impl ProviderProfiles {
    /// The route whose credentials `route` uses; model discovery runs against it.
    pub(super) fn credential_base(&self, route: &RouteId) -> Option<RouteId> {
        let settings = self.data.as_ref()?.current_route_settings().ok()?;
        let item = settings
            .route_summaries
            .iter()
            .find(|item| item.id == *route)?;
        Some(
            item.credential_route
                .clone()
                .unwrap_or_else(|| item.id.clone()),
        )
    }

    pub(super) fn credentials_changed(&mut self, base: &RouteId, cx: &mut Context<SettingsView>) {
        if self.model_page.as_ref() == Some(base) {
            self.find_models(base, cx);
        } else if let Some(page) = self.model_drafts.get_mut(base) {
            page.cancellation.cancel();
            page.loading = false;
        }
    }

    pub(in crate::settings_view) fn open_models(
        &mut self,
        route: RouteId,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(settings) = self
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok())
        else {
            return;
        };
        let Some(base) = self.credential_base(&route) else {
            return;
        };
        if self.model_page.as_ref() == Some(&base) {
            self.model_page = None;
            cx.notify();
            return;
        }
        self.model_page = Some(base.clone());
        self.model_drafts
            .entry(base.clone())
            .or_insert_with(|| ModelPage::new(base.clone(), &settings))
            .sync_default(&settings);
        self.find_models(&base, cx);
    }

    fn find_models(&mut self, route: &RouteId, cx: &mut Context<SettingsView>) {
        let (Some(page), Some(data)) = (self.model_drafts.get_mut(route), self.data.clone()) else {
            return;
        };
        let data = crate::runtime_data::RuntimeModelData::new(data, None);
        page.cancellation.cancel();
        page.cancellation = CancellationToken::new();
        page.loading = true;
        page.error = None;
        let route = route.clone();
        let cancellation = page.cancellation.clone();
        page.task = Some(cx.spawn(async move |this, cx| {
            let listing = model_catalog::live(&data, route.clone(), &cancellation).await;
            this.update(cx, |view, cx| {
                let (Some(listing), Some(page)) =
                    (listing, view.provider_profiles.model_drafts.get_mut(&route))
                else {
                    return;
                };
                page.loading = false;
                match listing {
                    Ok(models) => page.apply_live(models),
                    Err(error) => {
                        page.error =
                            Some(format!("Couldn’t fetch the live list ({}).", error.message));
                        if error.sign_in_required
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
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle_model(
        &mut self,
        route: &RouteId,
        model: &str,
        on: bool,
        cx: &mut Context<SettingsView>,
    ) {
        let (Some(data), Some(page)) = (self.data.clone(), self.model_drafts.get_mut(route)) else {
            return;
        };
        if page.saving {
            return;
        }
        let previous = page.selected.clone();
        if on {
            page.selected.insert(model.to_owned());
        } else {
            page.selected.remove(model);
        }
        page.saving = true;
        page.error = None;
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
                    if result.is_err() {
                        page.selected = previous;
                        page.error = Some("Couldn’t save your model choice.".to_owned());
                    }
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
