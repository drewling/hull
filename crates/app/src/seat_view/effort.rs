use gpui::{Context, Window};
use hull_runtime::{ProviderEffort, RouteId};
use std::rc::Rc;

use super::SeatView;
use crate::toast_stack::{Notice, ToastWindowExt as _};

struct EffortSaveNotice;

pub(super) struct EffortSaveFailure {
    route: RouteId,
    effort: Option<ProviderEffort>,
}

impl SeatView {
    pub(crate) fn set_effort_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.effort_visible != visible {
            self.effort_visible = visible;
            if !visible {
                self.dismiss_effort_retry_toast(cx);
            }
            cx.notify();
        }
    }

    pub(super) fn route_effort(
        &self,
        cx: &Context<Self>,
    ) -> Option<(RouteId, Option<ProviderEffort>)> {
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
            .find_map(|(id, defaults)| (id == route).then_some(defaults.effort))
            .flatten();
        Some((route.clone(), effort))
    }

    pub(super) fn expired_effort_recovery(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl gpui::IntoElement> {
        let failure = self.effort_retry.clone()?;
        if !self.effort_visible
            || window.has_toast1::<EffortSaveNotice>(("effort", cx.entity_id()), cx)
            || self.effort_task.is_some()
            || !self
                .route_effort(cx)
                .is_some_and(|(current, saved)| current == failure.route && saved != failure.effort)
        {
            return None;
        }
        let target = self.target;
        Some(crate::components::error_state(
            "composer-effort-content-retry",
            "Couldn’t save reasoning effort.",
            false,
            cx.listener(move |view, _, window, cx| {
                if view.target == target
                    && view
                        .effort_retry
                        .as_ref()
                        .is_some_and(|current| Rc::ptr_eq(current, &failure))
                {
                    view.save_effort(failure.route.clone(), failure.effort, window, cx);
                }
            }),
            cx,
        ))
    }

    pub(super) fn dismiss_effort_retry_toast(&mut self, cx: &mut Context<Self>) {
        let Some(failure) = self.effort_retry.as_ref() else {
            return;
        };
        let replacement = Rc::new(EffortSaveFailure {
            route: failure.route.clone(),
            effort: failure.effort,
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
                        .is_some_and(|current| Rc::ptr_eq(current, &replacement))
                })
                .unwrap_or(true)
            {
                drop(window.update(cx, |_, window, cx| {
                    window.remove_toast1::<EffortSaveNotice>(key, cx);
                }));
            }
        });
    }

    pub(super) fn save_effort(
        &mut self,
        route: RouteId,
        effort: Option<ProviderEffort>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.active
            || !self.effort_visible
            || self.effort_task.is_some()
            || self.composer_sending
        {
            return;
        }
        if !self
            .route_effort(cx)
            .is_some_and(|(current, saved)| current == route && saved != effort)
        {
            return;
        }
        window.remove_toast1::<EffortSaveNotice>(("effort", cx.entity_id()), cx);
        self.effort_retry = None;
        let data = self.data.clone();
        let target = self.target;
        self.effort_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = data.save_provider_route_effort(route.clone(), effort).await;
            // The seat or window may close while the save finishes.
            drop(view.update_in(cx, |view, window, cx| {
                view.effort_task = None;
                if result.is_err() && view.target == target {
                    let failure = Rc::new(EffortSaveFailure {
                        route: route.clone(),
                        effort,
                    });
                    view.effort_retry = Some(failure.clone());
                    let weak = cx.weak_entity();
                    if view.active && view.effort_visible {
                        window.push_toast(
                            Notice::error()
                                .id1::<EffortSaveNotice>(("effort", cx.entity_id()))
                                .message("Couldn’t save reasoning effort.")
                                .action(move |_, _| {
                                    let weak = weak.clone();
                                    let failure = failure.clone();
                                    crate::theme::toast_retry("retry-effort-save").on_click(
                                        move |_, window, cx| {
                                            // The toast can outlive the seat that created it.
                                            drop(weak.update(cx, |view, cx| {
                                                if view.target == target
                                                    && view.effort_retry.as_ref().is_some_and(
                                                        |current| Rc::ptr_eq(current, &failure),
                                                    )
                                                {
                                                    view.save_effort(
                                                        failure.route.clone(),
                                                        failure.effort,
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            }));
                                        },
                                    )
                                }),
                            cx,
                        );
                    }
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }
}
