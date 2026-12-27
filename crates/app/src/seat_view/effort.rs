use gpui::{App, Context, Window};
use hull_runtime::{ProviderEffort, RouteId};
use std::rc::Rc;

use super::SeatView;
use crate::toast_stack::{
    Failure, Notice, Retry, ToastWindowExt as _, defer_toast, sync_error_toast,
};

struct EffortSaveNotice;

#[derive(Clone)]
pub(super) struct EffortSaveFailure {
    route: RouteId,
    effort: Option<ProviderEffort>,
}

impl SeatView {
    pub(super) fn route_effort(&self, cx: &App) -> Option<(RouteId, Option<ProviderEffort>)> {
        self.data.data_dir()?;
        let picker = self.model_picker.as_ref()?.read(cx);
        if picker.submission_blocker().is_some() {
            return None;
        }
        let (route, effort) = picker.effort()?;
        let settings = self.data.current_route_settings().ok()?;
        if settings.provider_config_unavailable
            || !settings
                .route_summaries
                .iter()
                .any(|summary| summary.id == route && summary.supports_effort && summary.can_run())
        {
            return None;
        }
        Some((route, effort))
    }

    /// The effort levels the selected model advertises; none when its catalog lists none.
    pub(super) fn effort_levels(&self, cx: &App) -> Vec<ProviderEffort> {
        self.model_picker
            .as_ref()
            .map(|picker| picker.read(cx).effort_levels().to_vec())
            .unwrap_or_default()
    }

    pub(super) fn clear_effort_retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.effort_save_owner = Rc::new(());
        self.effort_retry = None;
        window.remove_toast1::<EffortSaveNotice>(("effort", cx.entity_id()), cx);
    }

    pub(super) fn dismiss_effort_retry_toast(&mut self, cx: &mut Context<Self>) {
        let Some(failure) = self.effort_retry.as_ref() else {
            return;
        };
        let replacement = failure.renewed();
        let key = ("effort", cx.entity_id());
        self.effort_retry = Some(replacement.clone());
        let seat = cx.weak_entity();
        let window = self.window_handle;
        cx.defer(move |cx| {
            if seat
                .read_with(cx, |view, _| {
                    view.effort_retry
                        .as_ref()
                        .is_none_or(|current| *current == replacement)
                })
                .unwrap_or(true)
            {
                drop(window.update(cx, |_, window, cx| {
                    window.remove_toast1::<EffortSaveNotice>(key, cx);
                }));
            }
        });
    }

    pub(super) fn restore_effort_retry_toast(&self, cx: &mut Context<Self>) {
        if self.effort_retry.is_none() {
            return;
        }
        defer_toast(self.window_handle, cx, |view, window, cx| {
            if view.active {
                view.show_effort_retry_toast(window, cx);
            }
        });
    }

    fn show_effort_retry_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        let failure = self.effort_retry.clone().filter(|failure| {
            self.route_effort(cx)
                .is_some_and(|(current, saved)| current == failure.route && saved != failure.effort)
        });
        let Some(failure) = failure else {
            return;
        };
        sync_error_toast(
            window,
            cx,
            Notice::error()
                .id1::<EffortSaveNotice>(("effort", cx.entity_id()))
                .message("Couldn’t save reasoning effort.")
                .sticky()
                .with_dismiss("dismiss-effort-save"),
            Some(failure),
            |view, _| view.effort_retry.clone(),
            Some(Retry::new(
                || {
                    crate::components::toast_retry("retry-effort-save")
                        .accessibility_label("Retry saving effort")
                },
                |view: &mut Self, _, window, cx| {
                    if let Some(failure) = view.effort_retry.clone() {
                        view.save_effort(failure.route.clone(), failure.effort.clone(), window, cx);
                    }
                },
            )),
        );
    }

    pub(super) fn save_effort(
        &mut self,
        route: RouteId,
        effort: Option<ProviderEffort>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.active || self.effort_task.is_some() || self.composer_sending {
            return;
        }
        let Some((current, saved)) = self.route_effort(cx) else {
            return;
        };
        if current != route {
            return;
        }
        self.clear_effort_retry(window, cx);
        if saved == effort {
            cx.notify();
            return;
        }
        let data =
            crate::runtime_data::RuntimeModelData::new(self.data.clone(), self.target.project);
        let target = self.target;
        let owner = self.effort_save_owner.clone();
        self.effort_task = Some(cx.spawn_in(window, async move |view, cx| {
            let change = hull_core::SeatModelRoute {
                account: route.as_str().to_owned(),
                model: String::new(),
                effort: Some(effort.clone().unwrap_or_default()),
                speed: None,
            };
            let result = data.request_seat_model_change(target.seat, change).await;
            // The seat or window may close while the save finishes.
            drop(view.update_in(cx, |view, window, cx| {
                view.effort_task = None;
                if result.is_ok()
                    && view.target == target
                    && let Some(picker) = &view.model_picker
                {
                    picker.update(cx, |picker, cx| picker.refresh_after_change(cx));
                }
                if result.is_err()
                    && view.target == target
                    && Rc::ptr_eq(&view.effort_save_owner, &owner)
                {
                    view.effort_retry = Some(Failure::new(EffortSaveFailure {
                        route: route.clone(),
                        effort,
                    }));
                    if view.active {
                        view.show_effort_retry_toast(window, cx);
                    }
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }
}
