use gpui::{AppContext, Context, Entity, Focusable, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_runtime::{
    ModelListCompleteness, ProviderConnectionError, ProviderRouteDraftHandle,
    ProviderRouteModelPreview, ProviderRoutePreviewOutcome, ProviderRouteSetupInput,
    ProviderRouteSetupKind, ProviderRouteSnapshot, ProviderRouteSummary,
};
use tokio_util::sync::CancellationToken;

use crate::{
    runtime_data::RuntimeHostData,
    settings_view::{SettingsEvent, SettingsView},
    toast_stack::{Notice, ToastWindowExt as _},
};

mod dialog;
mod status;
#[cfg(test)]
mod tests;

pub(super) use dialog::render_add_dialog;
pub(super) use status::render_status;

#[derive(Default)]
pub(super) struct RouteManagement {
    data: Option<RuntimeHostData>,
    snapshot: Option<ProviderRouteSnapshot>,
    loading: bool,
    load_task: Option<Task<()>>,
    flow: Option<AddFlow>,
    /// What the dialog shows while it leaves after Add took the flow; cleared once it is gone.
    leaving: Option<AddDialogDisplay>,
    dialog_scroll: gpui::ScrollHandle,
    model_scroll: gpui::ScrollHandle,
    preview_cancellation: Option<CancellationToken>,
    preview_task: Option<Task<()>>,
    operation: RouteOperation,
    add_task: Option<Task<()>>,
    retry_add: Option<(
        ProviderRouteDraftHandle,
        String,
        gpui::AnyWindowHandle,
        std::rc::Rc<()>,
    )>,
    notice: Option<&'static str>,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum RouteOperation {
    #[default]
    Idle,
    Adding,
}

type ModelFocus = (
    gpui::FocusHandle,
    std::rc::Rc<std::cell::Cell<bool>>,
    std::rc::Rc<std::cell::Cell<bool>>,
);

struct AddFlow {
    provider: ProviderRouteSetupKind,
    server_url: Entity<InputState>,
    api_key: Entity<InputState>,
    server_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    key_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    preview: Option<ProviderRouteModelPreview>,
    model_focus: Vec<ModelFocus>,
    selected_model_id: Option<String>,
    previewing: bool,
    message: Option<&'static str>,
    message_is_error: bool,
}

struct ProviderAddError;

#[derive(Clone)]
struct AddDialogDisplay {
    provider: Option<ProviderRouteSetupKind>,
    server_url: Option<Entity<InputState>>,
    api_key: Option<Entity<InputState>>,
    server_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    key_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    models: Vec<String>,
    model_focus: Vec<ModelFocus>,
    scroll: gpui::ScrollHandle,
    model_scroll: gpui::ScrollHandle,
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
        self.cancel_preview();
        self.flow = None;
        self.clear_add_retry(cx);
        self.data.clone_from(&data);
        self.snapshot = None;
        self.loading = false;
        // Reloading the saved snapshot does not refresh Runtime's route registry.
        self.notice = None;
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

    fn can_add_route(&self) -> bool {
        self.data.is_some() && self.snapshot.is_some() && !self.is_loading() && !self.is_adding()
    }

    fn dialog_display(&self) -> AddDialogDisplay {
        let Some(flow) = &self.flow else {
            if let Some(leaving) = &self.leaving {
                return leaving.clone();
            }
            return AddDialogDisplay {
                provider: None,
                server_url: None,
                api_key: None,
                server_was_focused: Default::default(),
                key_was_focused: Default::default(),
                models: Vec::new(),
                model_focus: Vec::new(),
                scroll: self.dialog_scroll.clone(),
                model_scroll: self.model_scroll.clone(),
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
            server_was_focused: flow.server_was_focused.clone(),
            key_was_focused: flow.key_was_focused.clone(),
            models: flow
                .preview
                .as_ref()
                .map_or_else(Vec::new, |preview| preview.model_ids.clone()),
            model_focus: flow.model_focus.clone(),
            scroll: self.dialog_scroll.clone(),
            model_scroll: self.model_scroll.clone(),
            selected_model_id: flow.selected_model_id.clone(),
            preview_message: flow.message,
            preview_message_is_error: flow.message_is_error,
            previewing: flow.previewing,
        }
    }

    pub(super) fn load_snapshot(&mut self, data: RuntimeHostData, cx: &mut Context<SettingsView>) {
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

    /// Adds a subscription sign-in row, closes the dialog and leaves Connect on the new row.
    pub(super) fn add_subscription(
        &mut self,
        provider: hull_runtime::auth::AuthProvider,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        gpui_component::WindowExt::close_dialog(window, cx);
        self.operation = RouteOperation::Adding;
        self.notice = Some("Adding provider…");
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = data.add_subscription_route(provider).await;
            this.update_in(cx, |view, window, cx| {
                let added = result.is_ok();
                view.provider_profiles
                    .route_management
                    .apply_add_result(result, window, cx);
                if added {
                    // Rows are built from the saved routes, so rebuild them to show Connect.
                    let data = view.provider_profiles.data.clone();
                    view.provider_profiles.set_data(data, cx);
                }
            })
            .ok();
        });
        self.add_task = Some(task);
        cx.notify();
    }

    fn choose_provider(
        &mut self,
        provider: ProviderRouteSetupKind,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        self.cancel_preview();
        self.dialog_scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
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
        let focus_input = if provider == ProviderRouteSetupKind::OpenAiCompatible {
            server_url.clone()
        } else {
            api_key.clone()
        };
        let previous_focus = window.focused(cx);
        self.flow = Some(AddFlow {
            provider,
            server_url,
            api_key,
            server_was_focused: Default::default(),
            key_was_focused: Default::default(),
            preview: None,
            model_focus: Vec::new(),
            selected_model_id: None,
            previewing: false,
            message: None,
            message_is_error: false,
        });
        self.notice = None;
        cx.on_next_frame(window, move |view, window, cx| {
            let current = &view.provider_profiles.route_management.flow;
            let still_current = current.as_ref().is_some_and(|flow| {
                flow.server_url.entity_id() == focus_input.entity_id()
                    || flow.api_key.entity_id() == focus_input.entity_id()
            });
            let focused = window.focused(cx);
            if still_current
                && gpui_component::WindowExt::has_active_dialog(window, cx)
                && (focused.is_none() || focused == previous_focus)
            {
                focus_input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
            }
        });
        cx.notify();
    }

    fn invalidate_preview(&mut self, cx: &mut Context<SettingsView>) {
        self.cancel_preview();
        if let Some(flow) = &mut self.flow {
            flow.preview = None;
            flow.model_focus.clear();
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
        flow.model_focus.clear();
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
                .preview_provider_route_models(input, task_cancellation)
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
                flow.model_focus = preview
                    .model_ids
                    .iter()
                    .map(|_| {
                        (
                            cx.focus_handle(),
                            std::rc::Rc::default(),
                            std::rc::Rc::default(),
                        )
                    })
                    .collect();
                flow.preview = Some(preview);
            }
            Ok(ProviderRoutePreviewOutcome::CatalogLimit) => {
                flow.message = Some(
                    "The model catalog exceeds Hull’s limit of 10,000 pages or 16 MiB of model IDs and page links.",
                );
                flow.message_is_error = true;
            }
            Ok(ProviderRoutePreviewOutcome::Failed) | Err(_) => {
                flow.message = Some("Could not check models. Review the server URL and API key.");
                flow.message_is_error = true;
            }
        }
        cx.notify();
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
        let display = self.dialog_display();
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
        self.leaving = Some(display);
        let draft = preview.handle;
        self.retry_add = Some((
            draft.clone(),
            selected_model_id.clone(),
            window.window_handle(),
            std::rc::Rc::new(()),
        ));
        self.operation = RouteOperation::Adding;
        window.remove_toast::<ProviderAddError>(cx);
        self.notice = Some("Adding provider…");
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = data.add_provider_route(draft, selected_model_id).await;
            this.update_in(cx, |view, window, cx| {
                view.provider_profiles
                    .route_management
                    .apply_add_result(result, window, cx);
            })
            .ok();
        });
        self.add_task = Some(task);
        cx.notify();
        true
    }

    pub(super) fn clear_add_retry(&mut self, cx: &mut Context<SettingsView>) {
        if let Some((_, _, handle, _)) = self.retry_add.take() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                if weak
                    .read_with(cx, |view, _| {
                        view.provider_profiles.route_management.retry_add.is_none()
                    })
                    .unwrap_or(false)
                {
                    cx.update_window(handle, |_, window, cx| {
                        window.remove_toast::<ProviderAddError>(cx);
                    })
                    .ok();
                }
            });
        }
    }

    fn retry_add(
        &mut self,
        identity: &std::rc::Rc<()>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        if self.operation != RouteOperation::Idle {
            return;
        }
        let (Some((draft, selected_model_id, _, current)), Some(data)) =
            (self.retry_add.clone(), self.data.clone())
        else {
            return;
        };
        if !std::rc::Rc::ptr_eq(identity, &current) {
            return;
        }
        self.operation = RouteOperation::Adding;
        window.remove_toast::<ProviderAddError>(cx);
        self.notice = Some("Saving provider…");
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = data.add_provider_route(draft, selected_model_id).await;
            this.update_in(cx, |view, window, cx| {
                view.provider_profiles
                    .route_management
                    .apply_add_result(result, window, cx);
            })
            .ok();
        });
        self.add_task = Some(task);
        cx.notify();
    }

    fn reset_add_form(&mut self, window: &mut Window, cx: &mut Context<SettingsView>) {
        self.cancel_preview();
        self.dialog_scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
        if let Some(flow) = self.flow.take() {
            clear_inputs(&flow, window, cx);
        }
        cx.notify();
    }

    fn apply_add_result(
        &mut self,
        result: Result<ProviderRouteSnapshot, ProviderConnectionError>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        self.operation = RouteOperation::Idle;
        self.notice = None;
        match result {
            Ok(snapshot) => {
                self.snapshot = Some(snapshot);
                self.retry_add = None;
                struct ProviderAdded;
                window.push_toast(
                    Notice::default()
                        .id::<ProviderAdded>()
                        .message("Provider added.")
                        .with_dismiss("provider-added-dismiss"),
                    cx,
                );
                cx.emit(SettingsEvent::ProviderChanged);
            }
            Err(_) if self.retry_add.is_some() => {
                let identity = std::rc::Rc::new(());
                if let Some((_, _, _, current)) = &mut self.retry_add {
                    *current = identity.clone();
                }
                let weak = cx.weak_entity();
                window.push_toast(
                    Notice::error()
                        .id::<ProviderAddError>()
                        .message("Couldn’t save provider.")
                        .action(move |_, _| {
                            let weak = weak.clone();
                            let identity = identity.clone();
                            crate::theme::toast_retry("settings-provider-add-retry").on_click(
                                move |_, window, cx| {
                                    weak.update(cx, |view, cx| {
                                        if view.page
                                            == crate::settings_view::SettingsPage::Providers
                                        {
                                            view.provider_profiles
                                                .route_management
                                                .retry_add(&identity, window, cx);
                                        }
                                    })
                                    .ok();
                                },
                            )
                        }),
                    cx,
                );
            }
            Err(_) => {}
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
