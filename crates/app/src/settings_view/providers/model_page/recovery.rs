use super::*;
use hull_runtime::{HostProviderConfigError, ProviderConnectionError};

fn discovery_notice(
    route: RouteId,
    (error, retryable): (Rc<str>, bool),
    visit: Rc<()>,
    message: String,
    cx: &mut Context<SettingsView>,
) -> crate::toast_stack::Notice {
    let view = cx.weak_entity();
    let (dismiss_view, dismiss_route, dismiss_error, dismiss_visit) =
        (view.clone(), route.clone(), error.clone(), visit.clone());
    let notice = crate::toast_stack::Notice::error()
        .id::<ProviderProfiles>()
        .message(message)
        .persistent()
        .with_dismiss("dismiss-provider-model-discovery")
        .on_dismiss(move |_, cx| {
            drop(dismiss_view.update(cx, |view, cx| {
                let profiles = &mut view.provider_profiles;
                if view.visible
                    && view.page == crate::settings_view::SettingsPage::Providers
                    && profiles.is_current_discovery_failure(
                        &dismiss_route,
                        &dismiss_error,
                        &dismiss_visit,
                        false,
                    )
                    && let Some(page) = profiles.model_drafts.get_mut(&dismiss_route)
                {
                    page.discovery_dismissed = true;
                    cx.notify();
                }
            }));
        });
    if !retryable {
        return notice;
    }
    notice.action(move |_, _| {
        let (view, route, error, visit) =
            (view.clone(), route.clone(), error.clone(), visit.clone());
        crate::theme::toast_retry("retry-provider-model-discovery").on_click(
            move |_, window, cx| {
                drop(view.update(cx, |view, cx| {
                    if view.visible
                        && view.page == crate::settings_view::SettingsPage::Providers
                        && view
                            .provider_profiles
                            .is_current_discovery_failure(&route, &error, &visit, false)
                        && view
                            .provider_profiles
                            .model_drafts
                            .get(&route)
                            .is_some_and(|page| page.discovery_retryable)
                    {
                        view.provider_profiles.find_models(window, cx);
                    }
                }));
            },
        )
    })
}

#[derive(Clone)]
enum FailedModelOperation {
    Save(Rc<[String]>),
    Refresh(Rc<()>),
    Discover(Rc<str>),
}

impl ProviderProfiles {
    fn failed_model_operation(&self) -> Option<(RouteId, String, FailedModelOperation)> {
        let failed = self
            .model_page
            .as_ref()
            .and_then(|route| self.model_drafts.get_key_value(route))
            .filter(|(_, page)| page.has_save_failure());
        if let Some((route, page)) = failed
            && let Some(failure) = &page.refresh_failure
        {
            return Some((
                route.clone(),
                "Models saved. Couldn’t refresh provider settings.".to_owned(),
                FailedModelOperation::Refresh(failure.clone()),
            ));
        }
        if let Some((route, page)) = failed
            && let Some(models) = &page.failed_models
        {
            return Some((
                route.clone(),
                format!("Couldn’t save {} models.", page.name),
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
                if self.model_page.as_ref() == Some(route)
                    && page.selected.len() == models.len()
                    && models.iter().all(|model| page.selected.contains(model))
                    && page
                        .failed_models
                        .as_ref()
                        .is_some_and(|live| Rc::ptr_eq(live, models)) =>
            {
                self.update_model_settings(route.clone(), Some(models.clone()), window, cx);
            }
            FailedModelOperation::Refresh(failure)
                if self.model_page.as_ref() == Some(route)
                    && page
                        .refresh_failure
                        .as_ref()
                        .is_some_and(|live| Rc::ptr_eq(live, failure)) =>
            {
                self.update_model_settings(route.clone(), None, window, cx);
            }
            _ => {}
        }
    }

    pub(in crate::settings_view::providers) fn model_content_recovery(
        &self,
        window: &Window,
        cx: &mut Context<SettingsView>,
    ) -> Option<gpui::AnyElement> {
        use crate::toast_stack::ToastWindowExt as _;
        let (route, message, failure) = self.failed_model_operation()?;
        if let FailedModelOperation::Discover(error) = failure {
            let visit = self.model_drafts.get(&route)?.model_visit.clone();
            if !self.model_drafts.get(&route)?.discovery_retryable
                || !self.is_current_discovery_failure(&route, &error, &visit, true)
            {
                return None;
            }
            return Some(
                crate::components::action_button(
                    "provider-model-content-retry",
                    crate::components::ActionVariant::Outline,
                    crate::components::ActionSize::Small,
                )
                .label("Retry model discovery")
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.visible
                        && view.page == crate::settings_view::SettingsPage::Providers
                        && view
                            .provider_profiles
                            .is_current_discovery_failure(&route, &error, &visit, true)
                        && view
                            .provider_profiles
                            .model_drafts
                            .get(&route)
                            .is_some_and(|page| page.discovery_retryable)
                    {
                        view.provider_profiles.find_models(window, cx);
                    }
                }))
                .into_any_element(),
            );
        }
        if window.has_toast::<Self>(cx) {
            return None;
        }
        Some(
            crate::components::error_state(
                "provider-model-content-retry",
                message,
                false,
                cx.listener(move |view, _, window, cx| {
                    if view.visible && view.page == crate::settings_view::SettingsPage::Providers {
                        view.provider_profiles
                            .retry_model_operation(&route, &failure, window, cx);
                    }
                }),
                cx,
            )
            .into_any_element(),
        )
    }

    fn is_current_discovery_failure(
        &self,
        route: &RouteId,
        error: &Rc<str>,
        visit: &Rc<()>,
        dismissed: bool,
    ) -> bool {
        matches!(self.failed_model_operation(), Some((current, _, FailedModelOperation::Discover(live)))
            if &current == route && Rc::ptr_eq(&live, error))
            && self.model_drafts.get(route).is_some_and(|page| {
                page.discovery_dismissed == dismissed && Rc::ptr_eq(&page.model_visit, visit)
            })
    }

    pub(in crate::settings_view::providers) fn sync_discovery_toast(
        &mut self,
        active: bool,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        if matches!(
            self.failed_model_operation(),
            Some((_, _, FailedModelOperation::Discover(_)))
        ) {
            if let Some(page) = self
                .model_page
                .as_ref()
                .and_then(|route| self.model_drafts.get_mut(route))
            {
                page.model_visit = Rc::new(());
            }
            if active {
                self.refresh_model_toast(window, cx);
            } else {
                window.remove_toast::<Self>(cx);
            }
        }
    }

    pub(super) fn refresh_model_toast(&self, window: &mut Window, cx: &mut Context<SettingsView>) {
        use crate::toast_stack::ToastWindowExt as _;
        let Some((route, message, failure)) = self.failed_model_operation() else {
            window.remove_toast::<Self>(cx);
            return;
        };
        if let FailedModelOperation::Discover(error) = failure {
            if let Some(page) = self
                .model_drafts
                .get(&route)
                .filter(|page| !page.discovery_dismissed)
            {
                window.push_toast(
                    discovery_notice(
                        route,
                        (error, page.discovery_retryable),
                        page.model_visit.clone(),
                        message,
                        cx,
                    ),
                    cx,
                );
            } else {
                window.remove_toast::<Self>(cx);
            }
            return;
        }
        let weak = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<ProviderProfiles>()
                .with_dismiss("dismiss-provider-model-save")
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
                                if view.visible
                                    && view.page == crate::settings_view::SettingsPage::Providers
                                {
                                    view.provider_profiles
                                        .retry_model_operation(&route, &failure, window, cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    pub(super) fn save_models(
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
        self.update_model_settings(route.clone(), Some(models.into()), window, cx);
    }

    fn update_model_settings(
        &mut self,
        route: RouteId,
        models: Option<Rc<[String]>>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        // No selection is passed when recovering a refresh after a committed save.
        let (Some(data), Some(page)) = (self.data.clone(), self.model_drafts.get_mut(&route))
        else {
            return;
        };
        if page.saving || (models.is_some() && page.refresh_failure.is_some()) {
            return;
        }
        page.saving = true;
        page.failed_models = None;
        page.refresh_failure = None;
        page.save_retry_cancellation = CancellationToken::new();
        page.save_visit_cancellation = CancellationToken::new();
        // These tokens invalidate recovery UI only; an admitted write may still commit.
        let retry_cancellation = page.save_retry_cancellation.clone();
        let visit_cancellation = page.save_visit_cancellation.clone();
        let window_handle = window.window_handle();
        self.refresh_model_toast(window, cx);
        cx.spawn(async move |this, cx| {
            let result = match &models {
                Some(models) => {
                    data.save_provider_models(route.clone(), models.to_vec())
                        .await
                }
                None => data.refresh_provider_routes().await.map(|_| ()),
            };
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    let profiles = &mut view.provider_profiles;
                    if !profiles
                        .data
                        .as_ref()
                        .is_some_and(|current| current.same_host(&data))
                    {
                        return;
                    }
                    let current_visit = !visit_cancellation.is_cancelled()
                        && view.visible
                        && view.page == crate::settings_view::SettingsPage::Providers
                        && profiles.model_page.as_ref() == Some(&route);
                    if let Some(page) = profiles.model_drafts.get_mut(&route) {
                        page.saving = false;
                        match &result {
                            Ok(()) => {}
                            Err(_) if !current_visit => {}
                            Err(_) if models.is_none() => page.refresh_failure = Some(Rc::new(())),
                            Err(ProviderConnectionError::Configuration(
                                HostProviderConfigError::ModelsSavedRefreshFailed,
                            )) => page.refresh_failure = Some(Rc::new(())),
                            Err(_) if !retry_cancellation.is_cancelled() => {
                                page.failed_models = models
                            }
                            Err(_) => {}
                        }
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
