use gpui::{AnyElement, AppContext, Context, Entity, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_runtime::{
    ModelListCompleteness, ProviderConnectionError, ProviderRouteAddOutcome,
    ProviderRouteModelPreview, ProviderRoutePreviewOutcome, ProviderRouteSetupInput,
    ProviderRouteSetupKind, ProviderRouteSnapshot, ProviderRouteSummary,
};
use tokio_util::sync::CancellationToken;

use crate::{
    runtime_data::RuntimeHostData,
    settings_view::{SettingsEvent, SettingsView},
};

mod dialog;
mod status;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct RouteManagement {
    data: Option<RuntimeHostData>,
    snapshot: Option<ProviderRouteSnapshot>,
    loading: bool,
    load_task: Option<Task<()>>,
    flow: Option<AddFlow>,
    preview_cancellation: Option<CancellationToken>,
    preview_task: Option<Task<()>>,
    operation: RouteOperation,
    add_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    notice: Option<RouteNotice>,
    retry_runtime_refresh: bool,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum RouteOperation {
    #[default]
    Idle,
    Adding,
    RefreshingRuntime,
}

struct AddFlow {
    provider: ProviderRouteSetupKind,
    server_url: Entity<InputState>,
    api_key: Entity<InputState>,
    preview: Option<ProviderRouteModelPreview>,
    selected_model_id: Option<String>,
    previewing: bool,
    message: Option<&'static str>,
    message_is_error: bool,
}

#[derive(Clone, Copy)]
struct RouteNotice {
    message: &'static str,
    is_error: bool,
}

#[derive(Clone)]
struct AddDialogDisplay {
    provider: Option<ProviderRouteSetupKind>,
    server_url: Option<Entity<InputState>>,
    api_key: Option<Entity<InputState>>,
    models: Vec<String>,
    selected_model_id: Option<String>,
    preview_message: Option<&'static str>,
    preview_message_is_error: bool,
    previewing: bool,
}

impl RouteManagement {
    pub(super) fn set_data(
        &mut self,
        data: Option<RuntimeHostData>,
        cx: &mut Context<SettingsView>,
    ) {
        let retry_runtime_refresh = self.retry_runtime_refresh;
        let recovery_notice = if retry_runtime_refresh {
            self.notice
        } else {
            None
        };
        self.cancel_preview();
        self.flow = None;
        self.data.clone_from(&data);
        self.snapshot = None;
        self.loading = false;
        // Reloading the saved snapshot does not refresh Runtime's route registry.
        self.notice = recovery_notice;
        self.retry_runtime_refresh = retry_runtime_refresh;
        drop(self.load_task.take());
        if let Some(data) = data {
            self.load_snapshot(data, cx);
        }
        cx.notify();
    }

    pub(super) fn routes(&self) -> Option<&[ProviderRouteSummary]> {
        self.snapshot
            .as_ref()
            .map(|snapshot| snapshot.routes.as_slice())
    }

    pub(super) fn is_loaded(&self) -> bool {
        self.snapshot.is_some()
    }

    fn is_loading(&self) -> bool {
        self.loading
    }

    fn has_load_error(&self) -> bool {
        self.data.is_some() && !self.is_loading() && self.snapshot.is_none()
    }

    fn is_adding(&self) -> bool {
        self.operation == RouteOperation::Adding
    }

    fn is_refreshing_runtime(&self) -> bool {
        self.operation == RouteOperation::RefreshingRuntime
    }

    fn can_add_route(&self) -> bool {
        self.data.is_some()
            && self.snapshot.is_some()
            && !self.is_loading()
            && !self.is_adding()
            && !self.is_refreshing_runtime()
    }

    pub(super) fn render_add_dialog(&self, cx: &mut Context<SettingsView>) -> AnyElement {
        dialog::render_add_dialog(self, cx)
    }

    pub(super) fn render_status(&self, cx: &mut Context<SettingsView>) -> AnyElement {
        status::render_status(self, cx)
    }

    fn dialog_display(&self) -> AddDialogDisplay {
        let Some(flow) = &self.flow else {
            return AddDialogDisplay {
                provider: None,
                server_url: None,
                api_key: None,
                models: Vec::new(),
                selected_model_id: None,
                preview_message: None,
                preview_message_is_error: false,
                previewing: false,
            };
        };
        AddDialogDisplay {
            provider: Some(flow.provider),
            server_url: Some(flow.server_url.clone()),
            api_key: Some(flow.api_key.clone()),
            models: flow
                .preview
                .as_ref()
                .map_or_else(Vec::new, |preview| preview.model_ids.clone()),
            selected_model_id: flow.selected_model_id.clone(),
            preview_message: flow.message,
            preview_message_is_error: flow.message_is_error,
            previewing: flow.previewing,
        }
    }

    fn load_snapshot(&mut self, data: RuntimeHostData, cx: &mut Context<SettingsView>) {
        drop(self.load_task.take());
        self.loading = true;
        let task = cx.spawn(async move |this, cx| {
            let result = data.provider_route_snapshot().await;
            this.update(cx, |view, cx| {
                view.provider_profiles
                    .route_management
                    .apply_snapshot(result, cx);
            })
            .ok();
        });
        self.load_task = Some(task);
    }

    fn apply_snapshot(
        &mut self,
        result: Result<ProviderRouteSnapshot, ProviderConnectionError>,
        cx: &mut Context<SettingsView>,
    ) {
        self.loading = false;
        match result {
            Ok(snapshot) => self.snapshot = Some(snapshot),
            Err(_) => self.snapshot = None,
        }
        cx.notify();
    }

    fn retry_load(&mut self, cx: &mut Context<SettingsView>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.load_snapshot(data, cx);
        cx.notify();
    }

    fn choose_provider(
        &mut self,
        provider: ProviderRouteSetupKind,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        self.cancel_preview();
        let server_url = cx.new(|cx| InputState::new(window, cx).placeholder("Enter server URL"));
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Enter API key")
                .masked(true)
        });
        for input in [&server_url, &api_key] {
            cx.subscribe(input, |view, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    view.provider_profiles
                        .route_management
                        .invalidate_preview(cx);
                }
            })
            .detach();
        }
        self.flow = Some(AddFlow {
            provider,
            server_url,
            api_key,
            preview: None,
            selected_model_id: None,
            previewing: false,
            message: None,
            message_is_error: false,
        });
        self.notice = None;
        cx.notify();
    }

    fn back_to_choices(&mut self, window: &mut Window, cx: &mut Context<SettingsView>) {
        self.cancel_preview();
        if let Some(flow) = self.flow.take() {
            clear_inputs(&flow, window, cx);
        }
        cx.notify();
    }

    fn invalidate_preview(&mut self, cx: &mut Context<SettingsView>) {
        self.cancel_preview();
        if let Some(flow) = &mut self.flow {
            flow.preview = None;
            flow.selected_model_id = None;
            flow.message = None;
            flow.message_is_error = false;
        }
        cx.notify();
    }

    fn cancel_preview(&mut self) {
        if let Some(cancellation) = self.preview_cancellation.take() {
            cancellation.cancel();
        }
        drop(self.preview_task.take());
        if let Some(flow) = &mut self.flow {
            flow.previewing = false;
        }
    }

    fn submit_add_step(&mut self, window: &mut Window, cx: &mut Context<SettingsView>) -> bool {
        if self
            .flow
            .as_ref()
            .is_some_and(|flow| flow.preview.is_some() && flow.selected_model_id.is_some())
        {
            self.start_add(window, cx)
        } else {
            self.start_preview(cx);
            false
        }
    }

    fn start_preview(&mut self, cx: &mut Context<SettingsView>) {
        if self.flow.as_ref().is_none_or(|flow| flow.previewing) {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        let revision = snapshot.revision.clone();
        let Some(flow) = self.flow.as_mut() else {
            return;
        };
        let api_key = flow.api_key.read(cx).value().to_string();
        let server_url = flow.server_url.read(cx).value().to_string();
        let key_required = !matches!(flow.provider, ProviderRouteSetupKind::OpenAiCompatible);
        if key_required && api_key.trim().is_empty() {
            flow.message = Some("Enter an API key before checking models.");
            flow.message_is_error = true;
            cx.notify();
            return;
        }
        if matches!(flow.provider, ProviderRouteSetupKind::OpenAiCompatible)
            && server_url.trim().is_empty()
        {
            flow.message = Some("Enter a server URL before checking models.");
            flow.message_is_error = true;
            cx.notify();
            return;
        }
        let provider = flow.provider;
        flow.preview = None;
        flow.selected_model_id = None;
        flow.previewing = true;
        flow.message = None;
        flow.message_is_error = false;
        let input = ProviderRouteSetupInput {
            provider,
            server_url: matches!(provider, ProviderRouteSetupKind::OpenAiCompatible)
                .then_some(server_url),
            api_key: (!api_key.trim().is_empty()).then_some(api_key),
        };
        let cancellation = CancellationToken::new();
        self.preview_cancellation = Some(cancellation.clone());
        let task_cancellation = cancellation.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .preview_provider_route_models(revision, input, task_cancellation)
                .await;
            this.update(cx, |view, cx| {
                view.provider_profiles
                    .route_management
                    .apply_preview(result, cx);
            })
            .ok();
        });
        self.preview_task = Some(task);
        cx.notify();
    }

    fn apply_preview(
        &mut self,
        result: Result<ProviderRoutePreviewOutcome, ProviderConnectionError>,
        cx: &mut Context<SettingsView>,
    ) {
        self.preview_cancellation = None;
        let stale = matches!(&result, Ok(ProviderRoutePreviewOutcome::Stale { .. }));
        let Some(flow) = &mut self.flow else {
            return;
        };
        flow.previewing = false;
        match result {
            Ok(ProviderRoutePreviewOutcome::Models(preview)) => {
                flow.message = Some(match preview.completeness {
                    ModelListCompleteness::Complete => {
                        "The provider finished listing models. Availability is checked when a request runs."
                    }
                    ModelListCompleteness::Incomplete => {
                        "The model list may be incomplete. Availability is checked when a request runs."
                    }
                });
                flow.message_is_error = false;
                if preview.model_ids.is_empty() {
                    flow.message =
                        Some("No models were returned. Check the server URL and API key.");
                    flow.message_is_error = true;
                }
                flow.preview = Some(preview);
            }
            Ok(ProviderRoutePreviewOutcome::Stale { .. }) => {
                flow.message = Some("Provider settings changed. Check models again before adding.");
                flow.message_is_error = true;
            }
            Ok(ProviderRoutePreviewOutcome::Failed) | Err(_) => {
                flow.message = Some("Could not check models. Review the server URL and API key.");
                flow.message_is_error = true;
            }
        }
        if stale {
            self.reload_after_stale(cx);
        }
        cx.notify();
    }

    fn reload_after_stale(&mut self, cx: &mut Context<SettingsView>) {
        if let Some(data) = self.data.clone() {
            self.load_snapshot(data, cx);
        }
    }

    fn select_model(&mut self, model_id: String, cx: &mut Context<SettingsView>) {
        let Some(flow) = &mut self.flow else {
            return;
        };
        if flow
            .preview
            .as_ref()
            .is_some_and(|preview| preview.model_ids.iter().any(|model| model == &model_id))
        {
            flow.selected_model_id = Some(model_id);
        }
        cx.notify();
    }

    fn start_add(&mut self, window: &mut Window, cx: &mut Context<SettingsView>) -> bool {
        self.cancel_preview();
        let Some(mut flow) = self.flow.take() else {
            return false;
        };
        let (Some(preview), Some(selected_model_id), Some(data)) = (
            flow.preview.take(),
            flow.selected_model_id.take(),
            self.data.clone(),
        ) else {
            self.flow = Some(flow);
            return false;
        };
        clear_inputs(&flow, window, cx);
        let draft = preview.handle;
        self.operation = RouteOperation::Adding;
        self.notice = Some(RouteNotice {
            message: "Adding provider…",
            is_error: false,
        });
        self.retry_runtime_refresh = false;
        let task = cx.spawn(async move |this, cx| {
            let result = data.add_provider_route(draft, selected_model_id).await;
            this.update(cx, |view, cx| {
                view.provider_profiles
                    .route_management
                    .apply_add_result(result, cx);
            })
            .ok();
        });
        self.add_task = Some(task);
        cx.notify();
        true
    }

    fn close_add(&mut self, window: &mut Window, cx: &mut Context<SettingsView>) {
        self.cancel_preview();
        if let Some(flow) = self.flow.take() {
            clear_inputs(&flow, window, cx);
        }
        cx.notify();
    }

    fn apply_add_result(
        &mut self,
        result: Result<ProviderRouteAddOutcome, ProviderConnectionError>,
        cx: &mut Context<SettingsView>,
    ) {
        self.operation = RouteOperation::Idle;
        match result {
            Ok(ProviderRouteAddOutcome::Added { snapshot }) => {
                self.snapshot = Some(snapshot);
                self.notice = Some(RouteNotice {
                    message: "Provider added. Availability is checked when a request runs.",
                    is_error: false,
                });
                cx.emit(SettingsEvent::ProviderChanged);
            }
            Ok(ProviderRouteAddOutcome::Stale { .. }) => {
                self.notice = Some(RouteNotice {
                    message: "Provider settings changed before Add. Review the refreshed list and check models again.",
                    is_error: true,
                });
                self.retry_runtime_refresh = false;
                self.reload_after_stale(cx);
            }
            Ok(ProviderRouteAddOutcome::NotApplied) => {
                self.notice = Some(RouteNotice {
                    message: "Provider was not added. No changes were applied. Check provider settings before trying again.",
                    is_error: true,
                });
                self.retry_runtime_refresh = false;
                self.retry_load(cx);
            }
            Ok(ProviderRouteAddOutcome::Partial { snapshot }) => {
                self.snapshot = Some(snapshot);
                self.notice = Some(RouteNotice {
                    message: "Provider was saved, but Runtime routes were not refreshed.",
                    is_error: true,
                });
                self.retry_runtime_refresh = true;
            }
            Ok(ProviderRouteAddOutcome::Unknown { .. }) | Err(_) => {
                self.notice = Some(RouteNotice {
                    message: "Add status is uncertain. Review the refreshed list before trying again.",
                    is_error: true,
                });
                self.retry_runtime_refresh = true;
                self.retry_load(cx);
            }
        }
        cx.notify();
    }

    fn refresh_runtime_routes(&mut self, cx: &mut Context<SettingsView>) {
        if self.operation != RouteOperation::Idle {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.operation = RouteOperation::RefreshingRuntime;
        let task = cx.spawn(async move |this, cx| {
            let result = match data.refresh_provider_routes().await {
                Ok(_) => data.provider_route_snapshot().await,
                Err(error) => Err(error),
            };
            this.update(cx, |view, cx| {
                view.provider_profiles
                    .route_management
                    .apply_runtime_refresh(result, cx);
            })
            .ok();
        });
        self.refresh_task = Some(task);
        cx.notify();
    }

    fn apply_runtime_refresh(
        &mut self,
        result: Result<ProviderRouteSnapshot, ProviderConnectionError>,
        cx: &mut Context<SettingsView>,
    ) {
        self.operation = RouteOperation::Idle;
        match result {
            Ok(snapshot) => {
                self.snapshot = Some(snapshot);
                self.retry_runtime_refresh = false;
                self.notice = Some(RouteNotice {
                    message: "Provider routes refreshed.",
                    is_error: false,
                });
                cx.emit(SettingsEvent::ProviderChanged);
            }
            Err(_) => {
                self.retry_runtime_refresh = true;
                self.notice = Some(RouteNotice {
                    message: "Hull could not refresh provider routes. Try again.",
                    is_error: true,
                });
            }
        }
        cx.notify();
    }
}

fn clear_inputs(flow: &AddFlow, window: &mut Window, cx: &mut Context<SettingsView>) {
    flow.server_url
        .update(cx, |input, cx| input.set_value(String::new(), window, cx));
    flow.api_key
        .update(cx, |input, cx| input.set_value(String::new(), window, cx));
}
