use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{
    AppContext, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_component::input::InputState;
use gpui_component::{
    Disableable, h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
};

mod completion;
mod model_page;
mod route_management;
mod rows;

pub(super) use completion::schedule_toasts as schedule_feedback_toasts;
use completion::{reconnect_completion, sign_in_error_completion};
use route_management::RouteManagement;
use rows::render_connection_list;
use tokio_util::sync::CancellationToken;

use super::{SettingsEvent, SettingsView};
use crate::{
    components::settings_section,
    runtime_data::RuntimeHostData,
    theme::{BODY_SIZE, spacing},
};
use hull_runtime::{
    ProviderConnectionOption,
    auth::{OAuthCredentialObservationState, OAuthProfileCredentialObservation},
};

const SETTINGS_DEFAULT_MODEL_WIDTH: f32 = 320.0;
const AUTO_COMPACT_PERCENT_CHOICES: [u8; 5] = [70, 80, 85, 90, 95];

struct DefaultModelToast;

#[derive(Default)]
pub(super) struct ProviderProfiles {
    pub(super) scroll: gpui::ScrollHandle,
    data: Option<RuntimeHostData>,
    rows: Vec<ProviderProfileRow>,
    active_actions: HashSet<String>,
    load_error: Option<Rc<()>>,
    load_error_dismissed: bool,
    route_management: RouteManagement,
    default_retry: Option<Rc<hull_runtime::RouteId>>,
    default_saving: bool,
    default_task: Option<Task<()>>,
    model_page: Option<hull_runtime::RouteId>,
    model_drafts: HashMap<hull_runtime::RouteId, model_page::ModelPage>,
    feedback_toasts: HashSet<String>,
    /// Shared field for the code pasted while a Claude sign-in waits for the browser.
    pub(super) code_input: Option<gpui::Entity<InputState>>,
}

struct ProviderProfileRow {
    option: ProviderConnectionOption,
    label: Option<String>,
    status: ProfileStatus,
    action_focus: FocusHandle,
    busy: bool,
    feedback: Option<ProfileFeedback>,
    feedback_id: Rc<()>,
    feedback_dismissed: bool,
    observation_task: Option<Task<()>>,
    code_input: Option<gpui::Entity<InputState>>,
}

#[derive(Clone, PartialEq)]
struct ProfileFeedback {
    message: &'static str,
    is_error: bool,
    retry_sign_in: bool,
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
    /// A saved session exists; the model list request is confirming the provider accepts it.
    Verifying,
    SignInRequired,
    /// The provider could not be reached or answered with an error; retry on user action only.
    AccessUnchecked,
    Observed(OAuthCredentialObservationState),
    Unavailable,
}

#[derive(Clone, Copy)]
enum ProfileAction {
    SignIn,
    SignOut,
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
        // Re-entering Settings supplies a fresh RuntimeHostData handle for the same host.  Keep
        // the page's current rows, edits, errors, and route request in that case: replacing them
        // would both re-read the route file and make an unsaved provider edit disappear.
        if same_host {
            completion::schedule_toasts(cx);
            return;
        }
        if !same_host {
            self.model_page = None;
            self.model_drafts.clear();
            self.active_actions.clear();
            self.rows.clear();
        }
        self.data.clone_from(&data);
        completion::schedule_toasts(cx);
        self.load_error = None;
        self.load_error_dismissed = false;
        let Some(data) = data else {
            self.route_management.set_data(None, cx);
            self.rows.clear();
            cx.notify();
            return;
        };

        if let Ok(settings) = data.current_route_settings() {
            self.sync_model_defaults(&settings);
        }
        self.route_management.set_data(Some(data), cx);
        self.reload_profiles(cx);
    }

    /// Rereads provider connection choices after an explicit user retry or a successful add.
    /// Passive same-host re-entry intentionally does not call this because it would discard an
    /// in-progress provider setup.
    pub(super) fn reload_profiles(&mut self, cx: &mut Context<SettingsView>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let options = data.provider_connection_options();
        let Ok(options) = options else {
            self.load_error = Some(Rc::new(()));
            cx.notify();
            return;
        };

        self.load_error = None;
        self.load_error_dismissed = false;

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
                row.option.route_id == option.route_id && row.option.provider == option.provider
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
                busy,
                feedback: previous.and_then(|row| row.feedback.clone()),
                feedback_id: previous.map_or_else(|| Rc::new(()), |row| row.feedback_id.clone()),
                feedback_dismissed: previous.is_some_and(|row| row.feedback_dismissed),
                observation_task: None,
                code_input: self.code_input.clone(),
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
                    ActionVariant::Default,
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
                routes.into_iter().map(move |route| {
                    (
                        provider.to_owned(),
                        route.id.clone(),
                        crate::model_display::name(&route.model),
                    )
                })
            })
            .collect();
        let disabled = options.is_empty() || self.default_saving;
        let select = crate::components::select_trigger("settings-default-model", disabled, cx)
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
                            choices.clone(),
                            Some(handler.clone()),
                            None,
                            window,
                            cx,
                        )
                    });
                    let current_menu = std::rc::Rc::downgrade(&menu);
                    let popover = cx.entity().downgrade();
                    window
                        .subscribe(
                            &instance,
                            cx,
                            move |sender, _: &gpui::DismissEvent, window, cx| {
                                let current = current_menu.upgrade().is_some_and(|cache| {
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
            .child(self.render_seat_preference(cx))
            .child(self.render_auto_compact_percent(cx))
    }

    /// "Reasoning for new seats": how much reasoning Hull gives a seat when its creator names none.
    fn render_seat_preference(&self, cx: &mut Context<SettingsView>) -> impl gpui::IntoElement {
        use hull_runtime::SeatPreference::{Balanced, DeeperReasoning, Speed};
        const CHOICES: [(hull_runtime::SeatPreference, &str); 3] = [
            (Speed, "Prefer speed"),
            (Balanced, "Balanced"),
            (DeeperReasoning, "Prefer deeper reasoning"),
        ];
        let theme = cx.hull_theme();
        // Always the saved preference, so a failed save leaves the row showing what is in effect.
        let saved = self
            .data
            .as_ref()
            .map_or(Balanced, RuntimeHostData::seat_preference);
        let label = CHOICES
            .iter()
            .find(|(choice, _)| *choice == saved)
            .map_or("Balanced", |(_, label)| label);
        let weak = cx.weak_entity();
        let select = crate::components::select_trigger("settings-seat-preference", false, cx)
            .label(label)
            .w(px(SETTINGS_DEFAULT_MODEL_WIDTH))
            .accessibility_label(format!("Reasoning for new seats: {label}"))
            .dropdown_menu(move |menu, _, _| {
                CHOICES.into_iter().fold(
                    menu.min_w(px(SETTINGS_DEFAULT_MODEL_WIDTH)),
                    |menu, (choice, label)| {
                        let weak = weak.clone();
                        menu.item(PopupMenuItem::new(label).checked(saved == choice).on_click(
                            move |_, window, cx| {
                                weak.update(cx, |view, cx| {
                                    view.provider_profiles
                                        .save_seat_preference(choice, window, cx);
                                })
                                .ok();
                            },
                        ))
                    },
                )
            });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Reasoning for new seats"),
                    )
                    .child(select),
            )
            .child(
                div()
                    .text_size(px(crate::theme::META_SIZE))
                    .text_color(theme.text_muted)
                    .child(
                        "Used when no effort was chosen. A model’s own effort choice always wins.",
                    ),
            )
    }

    fn save_seat_preference(
        &self,
        preference: hull_runtime::SeatPreference,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = data.set_seat_preference(preference).await;
            cx.update_window(window_handle, |_, window, cx| {
                if result.is_err() {
                    use crate::toast_stack::ToastWindowExt as _;
                    window.push_toast(
                        crate::toast_stack::Notice::error()
                            .message("Couldn’t save the new-seat preference."),
                        cx,
                    );
                }
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .ok();
        })
        .detach();
    }

    fn render_auto_compact_percent(
        &self,
        cx: &mut Context<SettingsView>,
    ) -> impl gpui::IntoElement {
        let saved = self
            .data
            .as_ref()
            .map_or(90, RuntimeHostData::auto_compact_percent);
        let label = format!("{saved}%");
        let weak = cx.weak_entity();
        let select = crate::components::select_trigger("settings-auto-compact-percent", false, cx)
            .label(label.clone())
            .w(px(SETTINGS_DEFAULT_MODEL_WIDTH))
            .accessibility_label(format!("Auto-compact at: {label}"))
            .dropdown_menu(move |menu, _, _| {
                AUTO_COMPACT_PERCENT_CHOICES.into_iter().fold(
                    menu.min_w(px(SETTINGS_DEFAULT_MODEL_WIDTH)),
                    |menu, percent| {
                        let weak = weak.clone();
                        menu.item(
                            PopupMenuItem::new(format!("{percent}%"))
                                .checked(saved == percent)
                                .on_click(move |_, window, cx| {
                                    weak.update(cx, |view, cx| {
                                        view.provider_profiles
                                            .save_auto_compact_percent(percent, window, cx);
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
            });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Auto-compact at"),
                    )
                    .child(select),
            )
            .child(
                div()
                    .text_size(px(crate::theme::META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child(
                        "Hull compacts before a request reaches this much context so the provider has room to reply.",
                    ),
            )
    }

    fn save_auto_compact_percent(
        &self,
        percent: u8,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = data.set_auto_compact_percent(percent).await;
            cx.update_window(window_handle, |_, window, cx| {
                if result.is_err() {
                    use crate::toast_stack::ToastWindowExt as _;
                    window.push_toast(
                        crate::toast_stack::Notice::error()
                            .message("Couldn’t save the automatic compaction setting."),
                        cx,
                    );
                }
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .ok();
        })
        .detach();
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
                    crate::components::toast_retry("settings-default-model-retry").on_click(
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
        let theme = cx.hull_theme();
        let add_provider = route_management::render_add_dialog(&self.route_management, cx);
        let routes = self.route_management.routes().unwrap_or(&[]);
        let observe = |content: gpui::AnyElement| div().w_full().child(content);
        let has_route = routes.iter().any(|route| {
            route.credential_mode != hull_runtime::ProviderRouteCredentialMode::Subscription
        });
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));

        if self.data.is_none() {
            content = content.child(observe(
                Self::render_runtime_unavailable(runtime_starting, cx).into_any_element(),
            ));
        } else {
            content = content.child(observe(
                self.render_default_model(_window, cx).into_any_element(),
            ));
            if !self.rows.is_empty() || has_route {
                content = content.child(render_connection_list(self, routes, _window, cx));
            } else if self.route_management.is_loaded() {
                content = content.child(observe(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No provider routes are configured yet. Add a provider or connect a subscription below.")
                        .into_any_element(),
                ));
            }
            content = content.child(observe(
                route_management::render_status(self, _window, cx).into_any_element(),
            ));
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
        for page in self.model_drafts.values_mut() {
            page.sync_default(settings);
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
        let state = match result {
            Ok(observation) => observation.state,
            Err(_) => {
                if let Some(row) = self.row_mut(route_id) {
                    row.status = ProfileStatus::Unavailable;
                }
                cx.notify();
                return;
            }
        };
        if matches!(state, OAuthCredentialObservationState::SavedSession { .. }) {
            self.verify_access(route_id, state, cx);
        } else if let Some(row) = self.row_mut(route_id) {
            row.status = ProfileStatus::Observed(state);
        }
        cx.notify();
    }

    fn row_mut(&mut self, route_id: &hull_runtime::RouteId) -> Option<&mut ProviderProfileRow> {
        self.rows
            .iter_mut()
            .find(|row| row.option.route_id.as_str() == route_id.as_str())
    }

    /// Confirms a saved session with the model list request, the cheapest real provider call
    /// Hull already makes. Runs after sign-in, at launch and on retry, never in a loop.
    fn verify_access(
        &mut self,
        route_id: &hull_runtime::RouteId,
        saved: OAuthCredentialObservationState,
        cx: &mut Context<SettingsView>,
    ) {
        let (Some(data), Some(base)) = (self.data.clone(), self.credential_base(route_id)) else {
            return;
        };
        let data = crate::runtime_data::RuntimeModelData::new(data, None);
        let Some(row) = self.row_mut(route_id) else {
            return;
        };
        row.status = ProfileStatus::Verifying;
        let route_id = route_id.clone();
        row.observation_task = Some(cx.spawn(async move |this, cx| {
            let answer = crate::model_catalog::live(&data, base, &CancellationToken::new()).await;
            this.update(cx, |view, cx| {
                if let Some(answer) = answer {
                    view.provider_profiles
                        .apply_verification(&route_id, saved, answer.err(), cx);
                }
            })
            .ok();
        }));
    }

    fn apply_verification(
        &mut self,
        route_id: &hull_runtime::RouteId,
        saved: OAuthCredentialObservationState,
        error: Option<crate::model_catalog::ListError>,
        cx: &mut Context<SettingsView>,
    ) {
        if let Some(row) = self.row_mut(route_id) {
            row.status = verified_status(saved, error.as_ref());
            cx.notify();
        }
    }

    /// Hands the pasted code to the Claude sign-in waiting on this row and empties the field.
    /// The sign-in's own result then reports success or the specific failure.
    pub(super) fn submit_sign_in_code(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(row) = self.rows.get(index).filter(|row| row.busy) else {
            return;
        };
        let Some(input) = row.code_input.clone() else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        hull_runtime::auth::submit_sign_in_code(row.option.route_id.as_str(), text);
    }

    /// The row whose Claude sign-in is waiting for the browser, for the shared field's Enter key.
    pub(super) fn waiting_claude_row(&self) -> Option<usize> {
        self.rows.iter().position(|row| {
            row.busy && row.option.provider == hull_runtime::auth::AuthProvider::Anthropic
        })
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
        row.feedback = None;
        row.feedback_id = Rc::new(());
        row.feedback_dismissed = false;
        completion::schedule_toasts(cx);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = complete_profile_action(&data, &route_id, action).await;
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
                cx.update_window(window_handle, |_, _window, cx| {
                    this.update(cx, |view, cx| {
                        view.provider_profiles.credentials_changed(&route_id, cx);
                        cx.emit(super::SettingsEvent::ProviderCredentialsChanged);
                    })
                    .ok();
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
                                        .message(message)
                                        .with_dismiss("provider-connected-dismiss"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_compact_choices_keep_the_requested_default() {
        assert_eq!(AUTO_COMPACT_PERCENT_CHOICES, [70, 80, 85, 90, 95]);
    }
}

/// A saved session is connected only once the provider accepted it.
fn verified_status(
    saved: OAuthCredentialObservationState,
    error: Option<&crate::model_catalog::ListError>,
) -> ProfileStatus {
    match error {
        None => ProfileStatus::Observed(saved),
        Some(error) if error.sign_in_required => ProfileStatus::SignInRequired,
        Some(_) => ProfileStatus::AccessUnchecked,
    }
}

async fn complete_profile_action(
    data: &RuntimeHostData,
    route_id: &hull_runtime::RouteId,
    action: ProfileAction,
) -> ActionCompletion {
    match action {
        ProfileAction::SignIn => match data.reconnect_provider(route_id.clone()).await {
            Ok(()) => reconnect_completion(),
            Err(error) => sign_in_error_completion(&error),
        },
        ProfileAction::SignOut => ActionCompletion {
            feedback: Some(match data.logout_provider(route_id.clone()).await {
                Ok(()) => ProfileFeedback {
                    message: "Disconnected from this profile. Your model choice was left unchanged.",
                    is_error: false,
                    retry_sign_in: false,
                },
                Err(_) => ProfileFeedback {
                    message: "Could not confirm sign-out. Check the profile status before retrying.",
                    is_error: true,
                    retry_sign_in: false,
                },
            }),
            return_to_context: false,
            observe_status: true,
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

#[cfg(test)]
mod verification_tests {
    use super::*;
    use crate::model_catalog::ListError;
    use rows::status_presentation;

    const SAVED: OAuthCredentialObservationState = OAuthCredentialObservationState::SavedSession {
        access_token_expires_at_unix_seconds: 0,
        access_token_expired: false,
    };

    fn text(error: Option<ListError>) -> String {
        status_presentation(verified_status(SAVED, error.as_ref()))
    }

    #[test]
    fn a_saved_session_reads_connected_only_after_the_provider_accepts_it() {
        assert_eq!(status_presentation(ProfileStatus::Verifying), "Checking…");
        assert_eq!(text(None), "Connected");
        let refused = ListError {
            message: "401".to_owned(),
            sign_in_required: true,
        };
        assert_eq!(text(Some(refused)), "Access was refused. Sign in again.");
        let offline = ListError {
            message: "offline".to_owned(),
            sign_in_required: false,
        };
        assert_eq!(text(Some(offline)), "Couldn't check access. Retry.");
    }
}
