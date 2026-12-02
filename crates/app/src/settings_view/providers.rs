use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{
    AppContext, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable, h_flex, popover::Popover};

mod completion;
mod model_page;
mod route_management;
mod rows;

pub(super) use completion::schedule_toasts as schedule_feedback_toasts;
use completion::{reconnect_completion, sign_in_error_completion};
use model_page::render_connection_list;
use route_management::RouteManagement;

use super::{SettingsEvent, SettingsView};
use crate::{
    components::settings_section,
    runtime_data::RuntimeHostData,
    theme::{BODY_SIZE, spacing},
};
use hull_runtime::{
    ProviderConnectionOption,
    auth::{AuthProvider, OAuthCredentialObservationState, OAuthProfileCredentialObservation},
};

const SETTINGS_DEFAULT_MODEL_WIDTH: f32 = 320.0;

struct DefaultModelToast;

#[derive(Default)]
pub(super) struct ProviderProfiles {
    pub(super) scroll: gpui::ScrollHandle,
    data: Option<RuntimeHostData>,
    rows: Vec<ProviderProfileRow>,
    active_actions: HashSet<String>,
    load_error: bool,
    route_management: RouteManagement,
    default_retry: Option<Rc<hull_runtime::RouteId>>,
    default_saving: bool,
    default_task: Option<Task<()>>,
    model_page: Option<hull_runtime::RouteId>,
    model_drafts: HashMap<hull_runtime::RouteId, model_page::ModelPage>,
    feedback_toasts: HashSet<String>,
}

struct ProviderProfileRow {
    option: ProviderConnectionOption,
    label: Option<String>,
    status: ProfileStatus,
    action_focus: FocusHandle,
    route_retry_focus: FocusHandle,
    busy: bool,
    feedback: Option<ProfileFeedback>,
    feedback_id: Rc<()>,
    feedback_dismissed: bool,
    retry_sign_in_action: ProfileAction,
    observation_task: Option<Task<()>>,
}

#[derive(Clone, PartialEq)]
struct ProfileFeedback {
    message: &'static str,
    is_error: bool,
    retry_sign_in: bool,
    retry_route_refresh: bool,
    retry_saved_reconnect: bool,
    retry_default: Option<hull_runtime::RouteId>,
    retry_metadata: Option<(
        AuthProvider,
        hull_runtime::CredentialRef,
        Option<hull_runtime::RouteId>,
    )>,
}

#[derive(Clone)]
struct ActionCompletion {
    feedback: Option<ProfileFeedback>,
    return_to_context: bool,
    observe_status: bool,
    credentials_changed: bool,
}

struct ProviderActionContext {
    restore_focus: FocusHandle,
    parent_focus: FocusHandle,
    window_handle: gpui::AnyWindowHandle,
}

#[derive(Clone, Copy)]
enum ProfileStatus {
    Checking,
    Observed(OAuthCredentialObservationState),
    Unavailable,
}

#[derive(Clone, Copy)]
enum ProfileAction {
    SignIn,
    ImportClaudeCode,
    SignOut,
    RetryRoutes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProfileActionKind {
    Loading,
    SignOut,
    RetryStatus,
    TryAgain,
    SignIn,
    Disabled,
}

impl ProviderProfiles {
    pub(super) fn clear_add_retry(&mut self, cx: &mut Context<SettingsView>) {
        self.route_management.clear_add_retry(cx);
    }

    pub(super) fn set_data(
        &mut self,
        data: Option<RuntimeHostData>,
        cx: &mut Context<SettingsView>,
    ) {
        let same_host = self
            .data
            .as_ref()
            .zip(data.as_ref())
            .is_some_and(|(current, next)| current.same_host(next));
        if !same_host {
            self.model_page = None;
            self.model_drafts.clear();
            self.active_actions.clear();
        }
        self.data.clone_from(&data);
        completion::schedule_toasts(cx);
        self.load_error = false;
        let Some(data) = data else {
            self.route_management.set_data(None, cx);
            self.rows.clear();
            cx.notify();
            return;
        };

        if let Ok(settings) = data.current_route_settings() {
            self.sync_model_defaults(&settings);
        }
        let options = data.provider_connection_options();
        self.route_management.set_data(Some(data.clone()), cx);
        let Ok(options) = options else {
            self.rows.clear();
            self.load_error = true;
            cx.notify();
            return;
        };

        let previous_rows = std::mem::take(&mut self.rows);
        let mut totals = HashMap::<&'static str, usize>::new();
        for option in &options {
            *totals.entry(option.provider_name).or_default() += 1;
        }
        let mut seen = HashMap::<&'static str, usize>::new();
        for option in options {
            let count = seen.entry(option.provider_name).or_default();
            *count += 1;
            let ordinal = *count;
            let multiple = totals
                .get(option.provider_name)
                .copied()
                .unwrap_or_default()
                > 1;
            let label = multiple.then(|| {
                if option.selected {
                    "Default model".to_owned()
                } else {
                    format!("Model {ordinal}")
                }
            });
            let previous = previous_rows.iter().find(|row| {
                same_host
                    && row.option.route_id == option.route_id
                    && row.option.provider == option.provider
            });
            let busy = self.active_actions.contains(option.route_id.as_str());
            self.rows.push(ProviderProfileRow {
                option,
                label,
                status: ProfileStatus::Checking,
                action_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.action_focus.clone(),
                ),
                route_retry_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.route_retry_focus.clone(),
                ),
                busy,
                feedback: previous.and_then(|row| row.feedback.clone()),
                feedback_id: previous.map_or_else(|| Rc::new(()), |row| row.feedback_id.clone()),
                feedback_dismissed: previous.is_some_and(|row| row.feedback_dismissed),
                retry_sign_in_action: previous
                    .map_or(ProfileAction::SignIn, |row| row.retry_sign_in_action),
                observation_task: None,
            });
        }

        for index in 0..self.rows.len() {
            self.observe_row(index, cx);
        }
        cx.notify();
    }

    fn render_runtime_unavailable(
        runtime_starting: bool,
        cx: &mut Context<SettingsView>,
    ) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        h_flex()
            .items_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .flex_1()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child(if runtime_starting {
                        "Connecting to Hull…"
                    } else {
                        "Hull is not connected. Retry to reconnect."
                    }),
            )
            .child(
                action_button(
                    "settings-provider-runtime-retry",
                    ActionVariant::Outline,
                    ActionSize::Small,
                )
                .label(if runtime_starting {
                    "Connecting…"
                } else {
                    "Reconnect"
                })
                .disabled(runtime_starting)
                .on_click(cx.listener(|this, _, _, cx| this.retry_runtime(cx))),
            )
    }

    fn render_default_model(
        &self,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let settings = self
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok());
        let selected = self.default_retry.as_deref().cloned().or_else(|| {
            settings
                .as_ref()
                .and_then(|settings| settings.default_route.clone())
        });
        let routes = settings.as_ref().map(|settings| &settings.route_summaries);
        let selected_route = routes.and_then(|routes| {
            routes
                .iter()
                .find(|route| Some(&route.id) == selected.as_ref())
        });
        let available = selected_route.is_some_and(|route| {
            route.enabled && (route.has_credential_metadata || route.allows_keyless)
        });
        let label = selected_route.map_or_else(
            || "No models available".to_owned(),
            |route| {
                let name = crate::model_display::name(&route.model);
                if available {
                    name
                } else {
                    format!("Unavailable · {name}")
                }
            },
        );
        let mut groups =
            std::collections::BTreeMap::<&str, Vec<&hull_runtime::ConfiguredRouteSummary>>::new();
        if let Some(routes) = routes {
            for route in routes.iter().filter(|route| {
                route.enabled && (route.has_credential_metadata || route.allows_keyless)
            }) {
                groups.entry(route.provider_name).or_default().push(route);
            }
        }
        let options: Vec<_> = groups
            .into_iter()
            .flat_map(|(provider, routes)| {
                let latest =
                    crate::model_display::latest(routes.iter().map(|route| route.model.as_str()));
                let selected = selected.clone();
                routes
                    .into_iter()
                    .filter(move |route| {
                        latest.contains(&route.model.as_str())
                            || Some(&route.id) == selected.as_ref()
                    })
                    .map(move |route| {
                        (
                            provider.to_owned(),
                            route.id.clone(),
                            crate::model_display::name(&route.model),
                        )
                    })
            })
            .collect();
        let disabled = options.is_empty() || self.default_saving;
        let select =
            crate::components::select_trigger(Button::new("settings-default-model"), disabled, cx)
                .label(label)
                .w(px(SETTINGS_DEFAULT_MODEL_WIDTH))
                .disabled(disabled);
        let select = if disabled {
            select.into_any_element()
        } else {
            let mut group = String::new();
            let choices = options
                .into_iter()
                .map(|(provider, id, model)| {
                    let heading = (group != provider).then(|| provider.clone());
                    group = provider;
                    crate::composer_pill::ModelPickerChoice {
                        heading,
                        label: model,
                        selected: selected.as_ref() == Some(&id),
                        target: Some(crate::composer_pill::ModelChoiceTarget::Configured(
                            hull_core::SeatModelRoute {
                                route_id: id.as_str().to_owned(),
                            },
                        )),
                        ..Default::default()
                    }
                })
                .collect::<Vec<_>>();
            let menu = window
                .use_keyed_state("settings-default-model-menu", cx, |_, _| {
                    std::rc::Rc::new(std::cell::RefCell::<
                        Option<gpui::Entity<crate::composer_pill::model_menu::ModelMenu>>,
                    >::new(None))
                })
                .read(cx)
                .clone();
            let on_close = menu.clone();
            let fallback = menu
                .borrow()
                .as_ref()
                .map(|menu| menu.read(cx).fallback_scroll.clone())
                .unwrap_or_default();
            let content_fallback = fallback.clone();
            let weak = cx.weak_entity();
            let handler: crate::composer_pill::ModelChoiceListener =
                std::rc::Rc::new(move |target, window, cx| {
                    if let crate::composer_pill::ModelChoiceTarget::Configured(route) = target {
                        weak.update(cx, |view, cx| {
                            view.provider_profiles.save_default(
                                hull_runtime::RouteId::from(route.route_id.as_str()),
                                window,
                                cx,
                            );
                        })
                        .ok();
                    }
                });
            Popover::new("settings-default-model-popover")
                .constrain_height(true)
                .minimum_chrome_height(px(crate::theme::CONTROL_HEIGHT + spacing::SM * 2.))
                .fallback_active(fallback.1)
                .appearance(false)
                .trigger(select)
                .on_open_change(move |open, _, _| {
                    if !open {
                        *on_close.borrow_mut() = None;
                    }
                })
                .content(move |_, window, cx| {
                    if let Some(menu) = menu.borrow().clone() {
                        return menu;
                    }
                    let instance = cx.new(|cx| {
                        crate::composer_pill::model_menu::ModelMenu::new(
                            (choices.clone(), None, false, content_fallback.clone()),
                            Some(handler.clone()),
                            None,
                            window,
                            cx,
                        )
                    });
                    let focus_menu = instance.downgrade();
                    let current_menu = std::rc::Rc::downgrade(&menu);
                    let dismiss_menu = current_menu.clone();
                    let popover = cx.entity().downgrade();
                    let focus_popover = popover.clone();
                    let starting_focus = window.focused(cx);
                    let menu_id = instance.entity_id();
                    window.on_next_frame(move |window, cx| {
                        let (Some(menu), Some(cache), Some(popover)) = (
                            focus_menu.upgrade(),
                            current_menu.upgrade(),
                            focus_popover.upgrade(),
                        ) else {
                            return;
                        };
                        let current = cache
                            .borrow()
                            .as_ref()
                            .is_some_and(|menu| menu.entity_id() == menu_id);
                        let focus = menu.focus_handle(cx);
                        if current
                            && popover.read(cx).is_open()
                            && popover.focus_handle(cx).contains(&focus, window)
                            && window.focused(cx) == starting_focus
                        {
                            focus.focus(window, cx);
                        }
                    });
                    window
                        .subscribe(
                            &instance,
                            cx,
                            move |sender, _: &gpui::DismissEvent, window, cx| {
                                let current = dismiss_menu.upgrade().is_some_and(|cache| {
                                    cache
                                        .borrow()
                                        .as_ref()
                                        .is_some_and(|menu| menu.entity_id() == sender.entity_id())
                                });
                                if current && let Some(popover) = popover.upgrade() {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                }
                            },
                        )
                        .detach();
                    *menu.borrow_mut() = Some(instance.clone());
                    instance
                })
                .into_any_element()
        };
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::XS)).child(
            h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Default model"),
                )
                .child(select),
        );
        use crate::toast_stack::ToastWindowExt as _;
        if let Some(route) = self.default_retry.clone()
            && !self.default_saving
            && !window.has_toast::<DefaultModelToast>(cx)
        {
            content = content.child(crate::components::error_state(
                "settings-default-model-content-retry",
                "Couldn’t change the default model.",
                false,
                cx.listener(move |view, _, window, cx| {
                    view.provider_profiles
                        .retry_default_save(&route, window, cx);
                }),
                cx,
            ));
        }
        if selected_route.is_some() && !available {
            content = content.child(
                div()
                    .text_size(px(crate::theme::META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Saved default is unavailable. Choose another model."),
            );
        }
        content
    }

    fn retry_default_save(
        &mut self,
        failure: &Rc<hull_runtime::RouteId>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        if !self.default_saving
            && self
                .default_retry
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, failure))
        {
            self.save_default(failure.as_ref().clone(), window, cx);
        }
    }

    fn save_default(
        &mut self,
        route: hull_runtime::RouteId,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        use crate::toast_stack::ToastWindowExt as _;
        window.remove_toast::<DefaultModelToast>(cx);
        let window_handle = window.window_handle();
        self.default_saving = true;
        self.default_retry = None;
        self.default_task = Some(cx.spawn(async move |this, cx| {
            let result = data.set_default_provider_route(route.clone()).await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    let profiles = &mut view.provider_profiles;
                    profiles.default_saving = false;
                    if result.is_err() {
                        let failure = Rc::new(route);
                        profiles.default_retry = Some(failure.clone());
                        Self::show_default_error(failure, window, cx);
                    } else {
                        profiles.route_management.load_snapshot(data.clone(), cx);
                        cx.emit(SettingsEvent::ProviderChanged);
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_default_error(
        failure: Rc<hull_runtime::RouteId>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let weak = cx.weak_entity();
        use crate::toast_stack::ToastWindowExt as _;
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<DefaultModelToast>()
                .content(|| {
                    use gpui_kit::TestSupportExt as _;
                    div()
                        .id("default-model-error")
                        .role(gpui::Role::Status)
                        .aria_label("Couldn’t change the default model.")
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .child("Couldn’t change the default model.")
                        .test_support()
                        .into_any_element()
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let failure = failure.clone();
                    crate::theme::toast_retry("settings-default-model-retry").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                view.provider_profiles
                                    .retry_default_save(&failure, window, cx);
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    pub(super) fn render(
        &self,
        runtime_starting: bool,
        _window: &mut gpui::Window,
        cx: &mut Context<SettingsView>,
    ) -> gpui::AnyElement {
        #[cfg(target_os = "macos")]
        let glass = crate::composer_pill::control_glass::enabled(_window)
            && !gpui_component::WindowExt::has_active_dialog(_window, cx);
        #[cfg(not(target_os = "macos"))]
        let glass = false;
        let theme = cx.hull_theme();
        let add_provider = route_management::render_add_dialog(&self.route_management, glass, cx);
        let routes = self.route_management.routes().unwrap_or(&[]);
        let has_route = routes.iter().any(|route| {
            route.credential_mode != hull_runtime::ProviderRouteCredentialMode::Subscription
        });
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));

        if self.data.is_none() {
            content = content.child(Self::render_runtime_unavailable(runtime_starting, cx));
        } else {
            if self.load_error {
                content = content.child(crate::components::error_row(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.status_error)
                        .child("Subscription provider profiles could not be loaded."),
                    action_button(
                        "settings-provider-profiles-retry-load",
                        ActionVariant::Outline,
                        ActionSize::Small,
                    )
                    .label("Retry")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let data = this.provider_profiles.data.clone();
                        this.provider_profiles.set_data(data, cx);
                    })),
                ));
            }
            content = content.child(self.render_default_model(_window, cx));
            if !self.rows.is_empty() || has_route {
                content = content.child(render_connection_list(self, routes, glass, _window, cx));
            } else if self.route_management.is_loaded() {
                content = content.child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No provider routes are configured yet. Add a provider or connect a subscription below."),
                );
            }
            content = content.child(route_management::render_status(
                &self.route_management,
                _window,
                cx,
            ));
            if let Some(recovery) = self.model_content_recovery(_window, cx) {
                content = content.child(recovery);
            }
        }
        settings_section(
            "Providers",
            "Connect providers and manage the models you use.",
            Some(add_provider),
            content,
            cx,
        )
        .into_any_element()
    }

    fn sync_model_defaults(&mut self, settings: &hull_runtime::HostProviderRouteSettings) {
        for (base, page) in &mut self.model_drafts {
            page.default_model = settings
                .route_summaries
                .iter()
                .find(|route| {
                    Some(&route.id) == settings.default_route.as_ref()
                        && (&route.id == base || route.credential_route.as_ref() == Some(base))
                })
                .map(|route| route.model.clone());
            if let Some(model) = &page.default_model {
                page.selected.insert(model.clone());
                if !page.models.contains(model) {
                    page.models.push(model.clone());
                }
            }
        }
    }

    fn observe_row(&mut self, index: usize, cx: &mut Context<SettingsView>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        drop(row.observation_task.take());
        row.status = ProfileStatus::Checking;
        let option = row.option.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .observe_provider_profile_credentials(option.clone())
                .await;
            // The view or window may already be closed.
            this.update(cx, |view, cx| {
                view.provider_profiles
                    .apply_observation(&option.route_id, result, cx);
            })
            .ok();
        });
        if let Some(row) = self.rows.get_mut(index) {
            row.observation_task = Some(task);
        }
    }

    fn apply_observation(
        &mut self,
        route_id: &hull_runtime::RouteId,
        result: Result<OAuthProfileCredentialObservation, hull_runtime::ProviderConnectionError>,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.option.route_id.as_str() == route_id.as_str())
        else {
            return;
        };
        row.status = match result {
            Ok(observation) => ProfileStatus::Observed(observation.state),
            Err(_) => ProfileStatus::Unavailable,
        };
        cx.notify();
    }

    fn start_action(
        &mut self,
        index: usize,
        action: ProfileAction,
        context: ProviderActionContext,
        cx: &mut Context<SettingsView>,
    ) {
        let ProviderActionContext {
            restore_focus,
            parent_focus,
            window_handle,
        } = context;
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if row.busy {
            return;
        }
        let route_id = row.option.route_id.clone();
        if !self.active_actions.insert(route_id.as_str().to_owned()) {
            return;
        }
        row.busy = true;
        let retry = row.feedback.clone();
        row.feedback = None;
        row.feedback_id = Rc::new(());
        row.feedback_dismissed = false;
        completion::schedule_toasts(cx);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = complete_profile_action(&data, &route_id, action, retry).await;
            let return_to_context = outcome.return_to_context;
            let credentials_changed = outcome.credentials_changed;
            let success = outcome
                .feedback
                .as_ref()
                .filter(|feedback| !feedback.is_error)
                .map(|feedback| feedback.message);
            let observe_status = outcome.observe_status;
            let updated = this.update(cx, |view, cx| {
                let profiles = &mut view.provider_profiles;
                if !profiles.active_actions.remove(route_id.as_str()) {
                    return false;
                }
                if success.is_some()
                    && matches!(
                        action,
                        ProfileAction::SignIn | ProfileAction::ImportClaudeCode
                    )
                    && let Some(page) = profiles.model_drafts.get_mut(&route_id)
                    && !page.discovery_retryable
                {
                    page.load_error = None;
                    page.discovery_dismissed = false;
                }
                let Some(index) = profiles
                    .rows
                    .iter()
                    .position(|row| row.option.route_id.as_str() == route_id.as_str())
                else {
                    return false;
                };
                let row = &mut profiles.rows[index];
                row.busy = false;
                row.feedback = if return_to_context {
                    None
                } else {
                    outcome.feedback
                };
                if matches!(
                    action,
                    ProfileAction::SignIn | ProfileAction::ImportClaudeCode
                ) {
                    row.retry_sign_in_action = action;
                }
                row.feedback_id = Rc::new(());
                row.feedback_dismissed = false;
                completion::schedule_toasts(cx);
                if observe_status {
                    profiles.observe_row(index, cx);
                }
                cx.notify();
                true
            });
            if credentials_changed {
                this.update(cx, |_, cx| {
                    cx.emit(super::SettingsEvent::ProviderCredentialsChanged(
                        route_id.clone(),
                    ));
                })
                .ok();
            }
            // Even an error or a removed row may follow a completed credential change.
            this.update(cx, |_, cx| cx.emit(super::SettingsEvent::ProviderChanged))
                .ok();
            if updated.unwrap_or(false) {
                let focus = &restore_focus;
                let return_to_context = return_to_context
                    && this
                        .update(cx, |view, _| {
                            view.visible && view.page == super::SettingsPage::Providers
                        })
                        .unwrap_or(false);
                if return_to_context {
                    // The view or window may already be closed.
                    if let Some(message) = success {
                        window_handle
                            .update(cx, |_, window, cx| {
                                use crate::toast_stack::ToastWindowExt as _;
                                struct ProviderConnected;
                                window.push_toast(
                                    crate::toast_stack::Notice::default()
                                        .id::<ProviderConnected>()
                                        .message(message),
                                    cx,
                                );
                            })
                            .ok();
                    }
                    this.update(cx, |_, cx| cx.emit(super::SettingsEvent::ReturnToContext))
                        .ok();
                } else {
                    // The view or window may already be closed.
                    window_handle
                        .update(cx, |_, window, cx| {
                            if parent_focus.contains_focused(window, cx) {
                                window.focus(focus, cx);
                            }
                        })
                        .ok();
                }
            }
        })
        .detach();
    }
}

async fn complete_profile_action(
    data: &RuntimeHostData,
    route_id: &hull_runtime::RouteId,
    action: ProfileAction,
    retry: Option<ProfileFeedback>,
) -> ActionCompletion {
    let retry_metadata = retry
        .as_ref()
        .and_then(|feedback| feedback.retry_metadata.clone());
    let retry_default = retry
        .as_ref()
        .and_then(|feedback| feedback.retry_default.clone());
    let retry_saved_reconnect = retry
        .as_ref()
        .is_some_and(|feedback| feedback.retry_saved_reconnect);
    match (action, retry_metadata) {
        (action @ (ProfileAction::SignIn | ProfileAction::ImportClaudeCode), _) => match data
            .reconnect_provider(
                route_id.clone(),
                matches!(action, ProfileAction::ImportClaudeCode),
            )
            .await
        {
            Ok(outcome) => reconnect_completion(&outcome),
            Err(error) => sign_in_error_completion(&error),
        },
        (ProfileAction::SignOut, _) => ActionCompletion {
            feedback: Some(match data.logout_provider(route_id.clone()).await {
                Ok(()) => ProfileFeedback {
                    message: "Disconnected from this profile. Your model choice was left unchanged.",
                    is_error: false,
                    retry_sign_in: false,
                    retry_route_refresh: false,
                    retry_saved_reconnect: false,
                    retry_default: None,
                    retry_metadata: None,
                },
                Err(_) => ProfileFeedback {
                    message: "Could not confirm sign-out. Check the profile status before retrying.",
                    is_error: true,
                    retry_sign_in: false,
                    retry_route_refresh: false,
                    retry_saved_reconnect: false,
                    retry_default: None,
                    retry_metadata: None,
                },
            }),
            return_to_context: false,
            observe_status: true,
            credentials_changed: false,
        },
        (ProfileAction::RetryRoutes, Some(retry)) => {
            match data
                .retry_provider_metadata(route_id.clone(), retry.clone())
                .await
            {
                Ok(outcome) => reconnect_completion(&outcome),
                Err(_) => ActionCompletion {
                    feedback: Some(ProfileFeedback {
                        message: "Hull couldn't update provider connection details.",
                        is_error: true,
                        retry_sign_in: false,
                        retry_route_refresh: true,
                        retry_saved_reconnect: false,
                        retry_default: None,
                        retry_metadata: Some(retry),
                    }),
                    return_to_context: false,
                    observe_status: true,
                    credentials_changed: false,
                },
            }
        }
        (ProfileAction::RetryRoutes, None) if retry_saved_reconnect => {
            match data
                .retry_provider_routes(route_id.clone(), retry_default.clone())
                .await
            {
                Ok(_) => ActionCompletion {
                    feedback: Some(ProfileFeedback {
                        message: "Provider models refreshed.",
                        is_error: false,
                        retry_sign_in: false,
                        retry_route_refresh: false,
                        retry_saved_reconnect: false,
                        retry_default: None,
                        retry_metadata: None,
                    }),
                    return_to_context: true,
                    observe_status: true,
                    credentials_changed: true,
                },
                Err(_) => ActionCompletion {
                    feedback: Some(ProfileFeedback {
                        message: "Hull could not refresh provider models. Try again.",
                        is_error: true,
                        retry_sign_in: false,
                        retry_route_refresh: true,
                        retry_saved_reconnect: true,
                        retry_default,
                        retry_metadata: None,
                    }),
                    return_to_context: false,
                    observe_status: true,
                    credentials_changed: false,
                },
            }
        }
        (ProfileAction::RetryRoutes, None) => ActionCompletion {
            feedback: None,
            return_to_context: false,
            observe_status: false,
            credentials_changed: false,
        },
    }
}

fn provider_action_context(
    view: &SettingsView,
    restore_focus: FocusHandle,
    parent_focus: FocusHandle,
) -> ProviderActionContext {
    ProviderActionContext {
        restore_focus,
        parent_focus,
        window_handle: view.window_handle,
    }
}
