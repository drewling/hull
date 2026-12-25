use gpui::{App, Context, Window};
use hull_runtime::{ProviderEffort, RouteId};
use std::rc::Rc;

use super::SeatView;
use crate::toast_stack::{Notice, ToastWindowExt as _};

struct EffortSaveNotice;

pub(super) struct EffortSaveFailure {
    route: RouteId,
    effort: Option<ProviderEffort>,
    identity: Rc<()>,
}

impl SeatView {
    pub(super) fn route_effort(&self, cx: &App) -> Option<(RouteId, Option<ProviderEffort>)> {
        self.data.data_dir()?;
        let picker = self.model_picker.as_ref()?.read(cx);
        if picker.submission_blocker().is_some() {
            return None;
        }
        let route = picker.selected_route_id()?;
        let settings = self.data.current_route_settings().ok()?;
        if settings.provider_config_unavailable
            || !settings.route_summaries.iter().any(|summary| {
                &summary.id == route
                    && summary.enabled
                    && summary.supports_effort
                    && (summary.has_credential_metadata || summary.allows_keyless)
            })
        {
            return None;
        }
        let effort = settings
            .request_defaults
            .iter()
            .find_map(|(id, defaults)| (id == route).then(|| defaults.effort.clone()))
            .flatten()
            .filter(|effort| picker.effort_levels().contains(effort));
        Some((route.clone(), effort))
    }

    /// The effort levels the selected model advertises; none when its catalog lists none.
    pub(super) fn effort_levels(&self, cx: &App) -> Vec<ProviderEffort> {
        self.model_picker
            .as_ref()
            .map(|picker| picker.read(cx).effort_levels().to_vec())
            .unwrap_or_default()
    }

    pub(super) fn effort_recovery(&self, cx: &Context<Self>) -> Option<Rc<()>> {
        let failure = self.effort_retry.as_ref()?;
        (self.active
            && self.effort_task.is_none()
            && !self.composer_sending
            && self.route_effort(cx).is_some_and(|(current, saved)| {
                current == failure.route && saved != failure.effort
            }))
        .then(|| failure.identity.clone())
    }

    pub(super) fn retry_effort_save(
        &mut self,
        identity: &Rc<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .effort_recovery(cx)
            .is_some_and(|current| Rc::ptr_eq(&current, identity))
        {
            return;
        }
        if let Some(failure) = self.effort_retry.clone() {
            self.save_effort(failure.route.clone(), failure.effort.clone(), window, cx);
        }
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
        let replacement = Rc::new(EffortSaveFailure {
            route: failure.route.clone(),
            effort: failure.effort.clone(),
            identity: Rc::new(()),
        });
        let key = ("effort", cx.entity_id());
        self.effort_retry = Some(replacement.clone());
        let seat = cx.weak_entity();
        let window = self.window_handle;
        cx.defer(move |cx| {
            if seat
                .read_with(cx, |view, _| {
                    view.effort_retry
                        .as_ref()
                        .is_none_or(|current| Rc::ptr_eq(current, &replacement))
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
        let Some(failure) = self.effort_retry.clone() else {
            return;
        };
        let handle = self.window_handle;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            // The seat or window can close before this update.
            handle
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, cx| {
                        if view.active
                            && view
                                .effort_retry
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &failure))
                        {
                            view.show_effort_retry_toast(failure, window, cx);
                        }
                    })
                    .ok();
                })
                .ok();
        });
    }

    fn show_effort_retry_toast(
        &self,
        failure: Rc<EffortSaveFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .route_effort(cx)
            .is_some_and(|(current, saved)| current == failure.route && saved != failure.effort)
        {
            return;
        }
        let target = self.target;
        let view = cx.weak_entity();
        let (retry_view, retry_identity) = (view.clone(), failure.identity.clone());
        window.push_toast(
            Notice::error()
                .id1::<EffortSaveNotice>(("effort", cx.entity_id()))
                .message("Couldn’t save reasoning effort.")
                .sticky()
                .action(move |_, _| {
                    let (view, identity) = (retry_view.clone(), retry_identity.clone());
                    crate::components::toast_retry("retry-effort-save")
                        .accessibility_label("Retry saving effort")
                        .on_click(move |_, window, cx| {
                            // The seat can close before the toast is used.
                            drop(view.update(cx, |view, cx| {
                                view.retry_effort_save(&identity, window, cx);
                            }));
                        })
                })
                .with_dismiss("dismiss-effort-save")
                .on_dismiss(move |_, cx| {
                    // The seat can close before the toast is dismissed.
                    drop(view.update(cx, |view, cx| {
                        if view.target == target
                            && view
                                .effort_retry
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &failure))
                        {
                            view.effort_retry = None;
                            cx.notify();
                        }
                    }));
                }),
            cx,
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
        let data = self.data.clone();
        let target = self.target;
        let owner = self.effort_save_owner.clone();
        self.effort_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = data
                .save_seat_effort(target.project, target.seat, route.clone(), effort.clone())
                .await;
            // The seat or window may close while the save finishes.
            drop(view.update_in(cx, |view, window, cx| {
                view.effort_task = None;
                // The seat may now be on another saved route of the same model.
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
                    let failure = Rc::new(EffortSaveFailure {
                        route: route.clone(),
                        effort,
                        identity: Rc::new(()),
                    });
                    view.effort_retry = Some(failure.clone());
                    if view.active {
                        view.show_effort_retry_toast(failure, window, cx);
                    }
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }
}
