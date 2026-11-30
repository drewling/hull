use super::*;
use hull_runtime::{HostProviderConfigError, ProviderConnectionError};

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
            .filter(|(_, page)| page.has_save_failure())
            .or_else(|| {
                self.model_drafts
                    .iter()
                    .filter(|(_, page)| page.has_save_failure())
                    .min_by_key(|(route, _)| route.as_str())
            });
        if let Some((route, page)) = failed
            && let Some(failure) = &page.refresh_failure
        {
            return Some((
                route.clone(),
                format!(
                    "Saved {} models, but couldn’t refresh provider settings.",
                    page.name
                ),
                FailedModelOperation::Refresh(failure.clone()),
            ));
        }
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
                self.update_model_settings(route.clone(), Some(models.clone()), window, cx);
            }
            FailedModelOperation::Refresh(failure)
                if page
                    .refresh_failure
                    .as_ref()
                    .is_some_and(|live| Rc::ptr_eq(live, failure)) =>
            {
                self.update_model_settings(route.clone(), None, window, cx);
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

    pub(in crate::settings_view::providers) fn model_content_recovery(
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
                    if let Some(page) = profiles.model_drafts.get_mut(&route) {
                        page.saving = false;
                        match &result {
                            Ok(()) => {}
                            Err(_) if models.is_none() => page.refresh_failure = Some(Rc::new(())),
                            Err(ProviderConnectionError::Configuration(
                                HostProviderConfigError::ModelsSavedRefreshFailed,
                            )) => page.refresh_failure = Some(Rc::new(())),
                            Err(_) => page.failed_models = models,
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
