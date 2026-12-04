use gpui::{App, Context, Window};
use hull_runtime::{ProviderEffort, RouteId};
use std::rc::Rc;

use super::SeatView;
use crate::toast_stack::{Notice, ToastWindowExt as _};

struct EffortSaveNotice;

pub(super) struct EffortSaveFailure {
    route: RouteId,
    effort: Option<ProviderEffort>,
    dismissed: bool,
    identity: Rc<()>,
}

impl SeatView {
    pub(super) fn route_effort(
        &self,
        cx: &App,
    ) -> Option<(RouteId, Option<ProviderEffort>, Vec<String>)> {
        self.data.data_dir()?;
        let picker = self.model_picker.as_ref()?.read(cx);
        if picker.submission_blocker().is_some() {
            return None;
        }
        let route = picker.selected_route_id()?;
        let levels = picker.selected_efforts();
        if levels.is_empty() {
            return None;
        }
        let settings = self.data.current_route_settings().ok()?;
        if settings.provider_config_unavailable
            || !settings.route_summaries.iter().any(|summary| {
                &summary.id == route
                    && summary.enabled
                    && (summary.has_credential_metadata || summary.allows_keyless)
            })
        {
            return None;
        }
        let effort = settings
            .request_defaults
            .iter()
            .find_map(|(id, defaults)| (id == route).then(|| defaults.effort.clone()))
            .flatten();
        Some((route.clone(), effort, levels.to_vec()))
    }

    pub(super) fn dismissed_effort_recovery(&self, cx: &Context<Self>) -> Option<Rc<()>> {
        let failure = self.effort_retry.as_ref()?;
        (self.active
            && failure.dismissed
            && self.effort_task.is_none()
            && !self.composer_sending
            && self.route_effort(cx).is_some_and(|(current, saved, _)| {
                current == failure.route && saved != failure.effort
            }))
        .then(|| failure.identity.clone())
    }

    pub(super) fn retry_dismissed_effort(
        &mut self,
        identity: &Rc<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .dismissed_effort_recovery(cx)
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
            dismissed: failure.dismissed,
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
        let Some(failure) = self
            .effort_retry
            .clone()
            .filter(|failure| !failure.dismissed)
        else {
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
            .is_some_and(|(current, saved, _)| current == failure.route && saved != failure.effort)
        {
            return;
        }
        let target = self.target;
        let weak = cx.weak_entity();
        let dismiss_view = weak.clone();
        let dismiss_failure = failure.clone();
        window.push_toast(
            Notice::error()
                .id1::<EffortSaveNotice>(("effort", cx.entity_id()))
                .message("Couldn’t save reasoning effort.")
                .persistent()
                .with_dismiss("dismiss-effort-save")
                .on_dismiss(move |_, cx| {
                    // The seat can close before the toast is dismissed.
                    drop(dismiss_view.update(cx, |view, cx| {
                        if view.active
                            && view.target == target
                            && view
                                .effort_retry
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &dismiss_failure))
                        {
                            view.effort_retry = Some(Rc::new(EffortSaveFailure {
                                route: dismiss_failure.route.clone(),
                                effort: dismiss_failure.effort.clone(),
                                dismissed: true,
                                identity: Rc::new(()),
                            }));
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let failure = failure.clone();
                    crate::theme::toast_retry("retry-effort-save").on_click(move |_, window, cx| {
                        // The toast can outlive its seat.
                        drop(weak.update(cx, |view, cx| {
                            if view.active
                                && view.target == target
                                && view.effort_retry.as_ref().is_some_and(|current| {
                                    Rc::ptr_eq(current, &failure) && !current.dismissed
                                })
                            {
                                view.save_effort(
                                    failure.route.clone(),
                                    failure.effort.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }));
                    })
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
        let Some((current, saved, _)) = self.route_effort(cx) else {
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
                .save_provider_route_effort(route.clone(), effort.clone())
                .await;
            // The seat or window may close while the save finishes.
            drop(view.update_in(cx, |view, window, cx| {
                view.effort_task = None;
                if result.is_err()
                    && view.target == target
                    && Rc::ptr_eq(&view.effort_save_owner, &owner)
                {
                    let failure = Rc::new(EffortSaveFailure {
                        route: route.clone(),
                        effort,
                        dismissed: false,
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
