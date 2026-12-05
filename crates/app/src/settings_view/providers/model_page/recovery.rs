use super::*;
use hull_runtime::{HostProviderConfigError, ProviderConnectionError};

#[derive(Clone)]
enum FailedModelOperation {
    Save(Rc<[String]>),
    Refresh(Rc<()>),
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
        None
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

    /// A failed model list stays on the page with its message and a Retry beside it.
    fn discovery_retry(&self, cx: &mut Context<SettingsView>) -> Option<gpui::AnyElement> {
        let page = self
            .model_page
            .as_ref()
            .and_then(|route| self.model_drafts.get(route))?;
        if page.load_error.is_none() || !page.discovery_retryable {
            return None;
        }
        Some(
            crate::components::action_button(
                "provider-model-content-retry",
                crate::components::ActionVariant::Outline,
                crate::components::ActionSize::Small,
            )
            .label("Retry model discovery")
            .on_click(cx.listener(|view, _, window, cx| {
                if view.visible && view.page == crate::settings_view::SettingsPage::Providers {
                    view.provider_profiles.find_models(window, cx);
                }
            }))
            .into_any_element(),
        )
    }

    pub(in crate::settings_view::providers) fn model_content_recovery(
        &self,
        window: &Window,
        cx: &mut Context<SettingsView>,
    ) -> Option<gpui::AnyElement> {
        use crate::toast_stack::ToastWindowExt as _;
        let Some((route, message, failure)) = self.failed_model_operation() else {
            return self.discovery_retry(cx);
        };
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

    pub(super) fn refresh_model_toast(&self, window: &mut Window, cx: &mut Context<SettingsView>) {
        use crate::toast_stack::ToastWindowExt as _;
        let Some((route, message, failure)) = self.failed_model_operation() else {
            window.remove_toast::<Self>(cx);
            return;
        };
        let weak = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<ProviderProfiles>()
                .with_dismiss("dismiss-provider-model-save")
                .message(message)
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
