use std::{collections::HashSet, rc::Rc};

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, ElementExt as _, Sizable, h_flex,
    input::{Input, InputEvent, InputState},
};
use hull_runtime::{RouteId, RouteModelDiscovery};
use tokio_util::sync::CancellationToken;

use super::{ProviderProfiles, SettingsEvent, SettingsView};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};
use gpui_kit::{TestSupportExt, base::CheckboxState};

const PROVIDER_MODEL_ROW_HEIGHT: f32 = 48.0;
const PROVIDER_MODEL_LIST_HEIGHT: f32 = 144.0;
const PROVIDER_MODEL_SAVE_WIDTH: f32 = 144.0;
const PROVIDER_MODEL_FIND_WIDTH: f32 = 126.0;

#[derive(Clone)]
enum FailedModelOperation {
    Save(Rc<[String]>),
    Discover(Rc<str>),
}

pub(super) fn render_connection_list(
    profiles: &ProviderProfiles,
    routes: &[hull_runtime::ProviderRouteSummary],
    glass: bool,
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
        render_provider_card(profiles, &row.option.route_id, header, glass, cx)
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
                    render_provider_card(profiles, &route.route_id, header, glass, cx)
                }),
        )
        .collect::<Vec<_>>();
    let theme = cx.hull_theme();
    crate::components::outlined_surface(div(), theme)
        .w_full()
        .mt(px(spacing::XXXS))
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

fn render_provider_card(
    profiles: &ProviderProfiles,
    route: &hull_runtime::RouteId,
    header: gpui::AnyElement,
    glass: bool,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let page = profiles.model_drafts.get(route);
    let expanded = profiles.model_page.as_ref() == Some(route);
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(header)
        .when_some(page.filter(|_| expanded), |card, page| {
            card.child(
                page.render(
                    profiles
                        .model_drafts
                        .values()
                        .any(|page| page.failed_models.is_some()),
                    glass,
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
    pub(super) models: Vec<String>,
    pub(super) selected: HashSet<String>,
    pub(super) failed_models: Option<Rc<[String]>>,
    saving: bool,
    pub(super) default_model: Option<String>,
    search: Entity<InputState>,
    save_focus: gpui::FocusHandle,
    save_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    pub(super) loading: bool,
    load_error: Option<Rc<str>>,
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
            self.refresh_model_toast(window, cx);
            cx.notify();
            return;
        }
        if let Some(page) = self.model_drafts.get(&base) {
            let refresh = !page.loading && page.failed_models.is_none();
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
                models: routes.iter().map(|item| item.model.clone()).collect(),
                selected: routes
                    .iter()
                    .filter(|item| item.enabled)
                    .map(|item| item.model.clone())
                    .collect(),
                failed_models: None,
                saving: false,
                default_model: routes
                    .iter()
                    .find(|item| Some(&item.id) == settings.default_route.as_ref())
                    .map(|item| item.model.clone()),
                search,
                save_focus: cx.focus_handle(),
                save_was_focused: std::rc::Rc::default(),
                loading: false,
                load_error: None,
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
        page.cancellation.cancel();
        page.cancellation = CancellationToken::new();
        page.loading = true;
        page.load_error = None;
        let route = page.route.clone();
        let cancellation = page.cancellation.clone();
        let window_handle = window.window_handle();
        page.task = Some(cx.spawn(async move |this, cx| {
            let result = crate::runtime_data::RuntimeModelData::new(data, None)
                .discover_route_models(route.clone(), cancellation)
                .await;
            cx.update_window(window_handle, |_, window, cx| {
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
                        Ok(RouteModelDiscovery::Failed { reason }) => {
                            page.load_error = Some(reason.into())
                        }
                        Err(_) => {
                            page.load_error =
                                Some(format!("Couldn’t load {} models.", page.name).into());
                        }
                    }
                    view.provider_profiles.refresh_model_toast(window, cx);
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        self.refresh_model_toast(window, cx);
        cx.notify();
    }

    fn failed_model_operation(&self) -> Option<(RouteId, String, FailedModelOperation)> {
        let failed = self
            .model_page
            .as_ref()
            .and_then(|route| self.model_drafts.get_key_value(route))
            .filter(|(_, page)| page.failed_models.is_some())
            .or_else(|| {
                self.model_drafts
                    .iter()
                    .filter(|(_, page)| page.failed_models.is_some())
                    .min_by_key(|(route, _)| route.as_str())
            });
        if let Some((route, page)) = failed
            && let Some(models) = &page.failed_models
        {
            return Some((
                route.clone(),
                format!(
                    "Couldn’t save {} models. Retry saves the previous selection.",
                    page.name
                ),
                FailedModelOperation::Save(models.clone()),
            ));
        }
        let route = self.model_page.as_ref()?;
        let error = self.model_drafts.get(route)?.load_error.as_ref()?;
        Some((
            route.clone(),
            error.to_string(),
            FailedModelOperation::Discover(error.clone()),
        ))
    }

    fn retry_model_operation(
        &mut self,
        route: &RouteId,
        failure: &FailedModelOperation,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(page) = self.model_drafts.get(route) else {
            return;
        };
        match failure {
            FailedModelOperation::Save(models)
                if page
                    .failed_models
                    .as_ref()
                    .is_some_and(|live| Rc::ptr_eq(live, models)) =>
            {
                self.submit_model_save(route.clone(), models.to_vec(), window, cx);
            }
            FailedModelOperation::Discover(error)
                if self.model_page.as_ref() == Some(route)
                    && page
                        .load_error
                        .as_ref()
                        .is_some_and(|live| Rc::ptr_eq(live, error)) =>
            {
                self.find_models(window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn model_content_recovery(
        &self,
        window: &Window,
        cx: &mut Context<SettingsView>,
    ) -> Option<impl IntoElement> {
        use crate::toast_stack::ToastWindowExt as _;
        if window.has_toast::<Self>(cx) {
            return None;
        }
        let (route, message, failure) = self.failed_model_operation()?;
        Some(crate::components::error_state(
            "provider-model-content-retry",
            message,
            false,
            cx.listener(move |view, _, window, cx| {
                view.provider_profiles
                    .retry_model_operation(&route, &failure, window, cx);
            }),
            cx,
        ))
    }

    fn refresh_model_toast(&self, window: &mut Window, cx: &mut Context<SettingsView>) {
        use crate::toast_stack::ToastWindowExt as _;
        let Some((route, message, failure)) = self.failed_model_operation() else {
            window.remove_toast::<Self>(cx);
            return;
        };
        let weak = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<ProviderProfiles>()
                .content(move || {
                    div()
                        .id("provider-model-error-message")
                        .text_size(px(BODY_SIZE))
                        .role(gpui::Role::Label)
                        .aria_label(message.clone())
                        .child(message.clone())
                        .test_support()
                        .into_any_element()
                })
                .action(move |_, _| {
                    let route = route.clone();
                    let failure = failure.clone();
                    let weak = weak.clone();
                    crate::theme::toast_retry("provider-model-save-retry").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                view.provider_profiles
                                    .retry_model_operation(&route, &failure, window, cx);
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    fn save_models(
        &mut self,
        route: &RouteId,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        if self.model_page.as_ref() != Some(route) {
            return;
        }
        let Some(page) = self.model_drafts.get(route) else {
            return;
        };
        let mut models: Vec<_> = page.selected.iter().cloned().collect();
        models.sort();
        self.submit_model_save(route.clone(), models, window, cx);
    }

    fn submit_model_save(
        &mut self,
        route: RouteId,
        models: Vec<String>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let (Some(data), Some(page)) = (self.data.clone(), self.model_drafts.get_mut(&route))
        else {
            return;
        };
        if page.saving {
            return;
        }
        page.saving = true;
        page.failed_models = None;
        let data_dir = data.data_dir().map(std::path::Path::to_path_buf);
        let window_handle = window.window_handle();
        self.refresh_model_toast(window, cx);
        cx.spawn(async move |this, cx| {
            let result = data
                .save_provider_models(route.clone(), models.clone())
                .await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    let profiles = &mut view.provider_profiles;
                    if profiles.data.as_ref().and_then(|data| data.data_dir())
                        != data_dir.as_deref()
                    {
                        return;
                    }
                    if let Some(page) = profiles.model_drafts.get_mut(&route) {
                        page.saving = false;
                        page.failed_models = result.is_err().then(|| models.into());
                    }
                    if result.is_ok() {
                        cx.emit(SettingsEvent::ProviderChanged);
                    }
                    profiles.refresh_model_toast(window, cx);
                    cx.notify();
                })
                .ok();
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
        has_save_error: bool,
        _glass: bool,
        scroll: &gpui::ScrollHandle,
        cx: &mut Context<SettingsView>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let query = self.search.read(cx).value().to_lowercase();
        let rows = self
            .models
            .iter()
            .filter(|model| {
                model.to_lowercase().contains(&query)
                    || crate::model_display::name(model)
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|model| {
                let selected = self.selected.contains(model);
                let is_default = self.default_model.as_ref() == Some(model);
                let name = crate::model_display::name(model);
                let id = model.clone();
                let route = self.route.clone();
                let weak = cx.weak_entity();
                h_flex()
                    .w_full()
                    .min_h(px(PROVIDER_MODEL_ROW_HEIGHT))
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
                                }
                                cx.notify();
                            })
                            .ok();
                        }),
                    )
            })
            .collect::<Vec<_>>();
        let count = rows.len();
        let mut page = div()
            .w_full()
            .px(px(spacing::MD))
            .pt(px(spacing::XXS))
            .pb(px(spacing::MD))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .child(
                        div()
                            .text_size(px(crate::theme::LARGE_BODY_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Models"),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Choose the models you want to use."),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(spacing::SM))
                    .child(
                        Styled::h(
                            crate::components::search_input(Input::new(&self.search), cx)
                                .aria_label("Search models")
                                .small(),
                            px(crate::theme::CONTROL_HEIGHT),
                        )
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
                        !self.loading && (self.load_error.is_none() || has_save_error),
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
                                            .any(|page| page.failed_models.is_some());
                                        if profiles.model_page.as_ref() == Some(&route)
                                            && profiles.model_drafts.get(&route).is_some_and(
                                                |page| {
                                                    !page.loading
                                                        && (page.load_error.is_none()
                                                            || has_save_error)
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
                        .mt(px(spacing::SM))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No models found. Try another search or Find models."),
                )
                .into_any_element();
        }
        let radius = crate::theme::CONTROL_HEIGHT / 2.;
        let route = self.route.clone();
        let save = crate::components::action_button(
            format!("save-provider-models-{}", route.as_str()),
            crate::components::ActionVariant::Primary,
            crate::components::ActionSize::Default,
        )
        .label("Save")
        .disabled(self.saving)
        .w(px(PROVIDER_MODEL_SAVE_WIDTH))
        .on_click(cx.listener(move |view, _, window, cx| {
            view.provider_profiles.save_models(&route, window, cx);
        }));
        #[cfg(target_os = "macos")]
        let save = if _glass && !self.saving {
            div()
                .relative()
                .child(save.bg(gpui::transparent_black()).text_color(theme.text))
                .child(crate::composer_pill::control_glass::backplate(
                    format!("save-provider-models-glass-{}", self.route.as_str()),
                    radius,
                ))
                .into_any_element()
        } else {
            save.into_any_element()
        };
        page = page
            .child(
                crate::components::outlined_surface(div(), theme)
                    .id("provider-model-list")
                    .w_full()
                    .h(px(PROVIDER_MODEL_LIST_HEIGHT))
                    .overflow_y_scroll()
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
