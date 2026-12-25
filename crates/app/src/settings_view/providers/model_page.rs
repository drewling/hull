//! The models of one provider: the live list with a checkbox each. A toggle saves at once.
use std::collections::{HashMap, HashSet};

use gpui::{Context, ParentElement, Styled, Task, div, prelude::FluentBuilder, px};
use gpui_component::ElementExt as _;
use hull_runtime::{HostProviderRouteSettings, ProviderModel, RouteId};
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::components::{settings_row_shell, settings_row_text, settings_section};
use crate::model_catalog;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui_kit::base::CheckboxState;

/// How many of the provider's models show before "Show older models". The list is the provider's own
/// order, newest first where it says when each was made; it marks none as current.
const CURRENT_MODELS: usize = 6;

struct ModelFocus {
    model: String,
    handle: gpui::FocusHandle,
    row_revealed: std::rc::Rc<std::cell::Cell<bool>>,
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
        profiles.open_models(route.clone(), cx);
        if let Some(page) = profiles.model_drafts.get_mut(&route) {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            page.focus = Some(ModelFocus {
                model: action.model.clone(),
                handle,
                row_revealed: Default::default(),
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
    /// Models ticked or unticked here, which stay in view wherever they sit in the list.
    touched: HashSet<String>,
    show_older: bool,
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
            touched: HashSet::new(),
            show_older: false,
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
        group: gpui::Div,
        cx: &mut Context<SettingsView>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let route = self.route.clone();
        let current = |index: usize, id: &String| {
            index < CURRENT_MODELS
                || self.selected.contains(id)
                || self.touched.contains(id)
                || self.default_model.as_ref() == Some(id)
                || self.focus.as_ref().is_some_and(|focus| &focus.model == id)
        };
        let older = self
            .models
            .iter()
            .enumerate()
            .any(|(index, model)| !current(index, &model.id));
        let names = self
            .models
            .iter()
            .map(|model| crate::model_display::name(&model.id))
            .collect::<Vec<_>>();
        let mut uses = HashMap::<&str, usize>::new();
        for name in &names {
            *uses.entry(name).or_default() += 1;
        }
        let rows = self
            .models
            .iter()
            .zip(&names)
            .enumerate()
            .filter(|(index, (model, _))| self.show_older || current(*index, &model.id))
            .map(|(_, (model, name))| {
                // The ID tells apart two models that read the same.
                let shared_id = (uses.get(name.as_str()) > Some(&1))
                    .then(|| crate::format::without_control_and_bidi(&model.id));
                let spoken = match &shared_id {
                    Some(id) => format!("{name}, {id}"),
                    None => name.clone(),
                };
                let is_default = self.default_model.as_ref() == Some(&model.id);
                let (id, route) = (model.id.clone(), route.clone());
                let weak = cx.weak_entity();
                let focus = self.focus.as_ref().filter(|target| target.model == id);
                settings_row_shell()
                    .flex_nowrap()
                    .when_some(focus, |row, focus| {
                        row.on_prepaint(crate::components::reveal_focused(
                            crate::components::RevealScroll::BelowToast(outer.clone()),
                            focus.handle.clone(),
                            focus.row_revealed.clone(),
                        ))
                    })
                    .child(settings_row_text(name.clone(), shared_id, cx))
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
                        .accessibility_label(spoken)
                        .on_change(move |state, _, _, cx| {
                            weak.update(cx, |view, cx| {
                                let on = state == CheckboxState::Checked;
                                view.provider_profiles.toggle_model(&route, &id, on, cx);
                            })
                            .ok();
                        }),
                    )
            })
            .collect::<Vec<_>>();
        let mut page = div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::XS));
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
        if !rows.is_empty() {
            page = page.child(settings_section(
                "Models",
                Some("Shown in the model menu."),
                group.children(rows),
                cx,
            ));
        }
        if older {
            let route = self.route.clone();
            page = page.child(
                crate::components::action_button(
                    "provider-older-models",
                    crate::components::ActionVariant::Default,
                    crate::components::ActionSize::Default,
                )
                .label(if self.show_older {
                    "Hide older models"
                } else {
                    "Show older models"
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(page) = view.provider_profiles.model_drafts.get_mut(&route) {
                        page.show_older = !page.show_older;
                        cx.notify();
                    }
                })),
            );
        }
        page
    }
}

impl SettingsView {
    /// Shows one account's page in place of the list, with its Back button focused.
    pub(super) fn open_provider_account(
        &mut self,
        route: RouteId,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.provider_profiles.open_models(route, cx);
        self.scroll.set_offset(gpui::Point::default());
        if let Some(focus) = &self.provider_profiles.back_focus {
            focus.focus(window, cx);
        }
    }

    /// Back to the list, with focus on the row that was opened.
    pub(super) fn close_provider_account(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let profiles = &mut self.provider_profiles;
        if let Some(account) = profiles.model_page.take() {
            let row = profiles
                .rows
                .iter()
                .find(|row| row.option.route_id == account)
                .map(|row| &row.action_focus)
                .or_else(|| profiles.route_focus.get(&account));
            if let Some(focus) = row {
                focus.focus(window, cx);
            }
        }
        cx.notify();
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
        self.back_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true));
        self.model_page = Some(base.clone());
        // Where Back returns focus, however the page was opened.
        self.route_focus
            .entry(base.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true));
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
                            Some(format!("Couldn’t get the model list ({}).", error.message));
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
        page.touched.insert(model.to_owned());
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
