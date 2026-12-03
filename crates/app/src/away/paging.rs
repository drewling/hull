use super::*;
use crate::components::{ActionSize, ActionVariant, action_button, focus_reveal_region};
use crate::theme::spacing;
use gpui::{StatefulInteractiveElement, Window};
use gpui_component::{Disableable, button::Button};
use gpui_kit::base::ElementExt as _;

impl AwayView {
    pub(super) fn render_page_control(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if let (Some(interval), Some(cursor)) = (&self.interval, &self.next_cursor) {
            let interval = interval.id;
            let cursor = cursor.clone();
            let identity = self.page_identity.clone();
            let failure = self.page_failure.clone();
            if failure.is_none() {
                let scroll = self.scroll.clone();
                let weak = cx.weak_entity();
                let loading = self.page_loading;
                return Some(
                    div()
                        .pt(px(spacing::SM))
                        .when(loading, |page| {
                            page.child(
                                div()
                                    .id("away-page-loading")
                                    .role(gpui::Role::Status)
                                    .aria_label("Loading more…")
                                    .child("Loading more…"),
                            )
                        })
                        .on_prepaint(move |bounds, _, cx| {
                            let viewport = scroll.bounds();
                            if loading
                                || viewport.size.height <= px(0.)
                                || bounds.top() > viewport.bottom() + px(spacing::LG)
                            {
                                return;
                            }
                            let weak = weak.clone();
                            let identity = identity.clone();
                            let cursor = cursor.clone();
                            cx.defer(move |cx| {
                                // The view or its briefing may have changed since prepaint.
                                weak.update(cx, |view, cx| {
                                    if Rc::ptr_eq(&identity, &view.page_identity)
                                        && view.page_failure.is_none()
                                    {
                                        view.load_more(interval, &cursor, cx);
                                    }
                                })
                                .ok();
                            });
                        }),
                );
            }
            let focus = window.use_keyed_state("away-more-reveal", cx, |_, cx| {
                (cx.focus_handle(), Rc::<std::cell::Cell<bool>>::default())
            });
            let (focus, was_focused) = focus.read(cx).clone();
            let label = if self.page_loading {
                "Loading more…"
            } else {
                "Retry"
            };
            let control_id = format!(
                "away-load-more.{:p}.{:?}",
                Rc::as_ptr(&identity),
                failure.as_ref().map(Rc::as_ptr),
            );
            self.retain_page_focus(&control_id, window, cx);
            let control = action_button(control_id, ActionVariant::Ghost, ActionSize::Small)
                .accessibility_label(label)
                .when(self.page_loading, |button| {
                    button
                        .child(crate::hull_spinner::hull_spinner(
                            crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                            true,
                            cx,
                        ))
                        .child(label)
                })
                .when(!self.page_loading, |button| button.label(label))
                .disabled(self.page_loading || self.work != Work::Idle || self.briefing_loading)
                .on_click(cx.listener(move |view, _, _, cx| {
                    let same_failure = match (&failure, &view.page_failure) {
                        (Some(shown), Some(current)) => Rc::ptr_eq(shown, current),
                        (None, None) => true,
                        _ => false,
                    };
                    if Rc::ptr_eq(&identity, &view.page_identity) && same_failure {
                        if view.page_refresh_required {
                            if view.work == Work::Idle
                                && !view.briefing_loading
                                && !view.page_loading
                                && view.interval.as_ref().map(|value| value.id) == Some(interval)
                                && view.next_cursor.as_deref() == Some(cursor.as_str())
                            {
                                view.load_briefing(cx);
                                view.focus_done_pending = false;
                            }
                        } else {
                            view.load_more(interval, &cursor, cx);
                        }
                    }
                }));
            let mut page = div().pt(px(spacing::SM));
            if self.page_failure.is_some() {
                let message = if self.page_refresh_required {
                    "The briefing changed. Retry to reload it."
                } else {
                    "Couldn’t load more items."
                };
                page = page.child(
                    div()
                        .id("away-page-error")
                        .role(gpui::Role::Status)
                        .aria_label(message)
                        .child(message),
                );
            }
            return Some(page.child(
                focus_reveal_region(self.scroll.clone(), &focus, &was_focused).child(control),
            ));
        } else if self
            .page_focus
            .take()
            .is_some_and(|focus| focus.is_focused(window))
        {
            let done = window.use_keyed_state("away-done-reveal", cx, |_, cx| {
                (cx.focus_handle(), Rc::<std::cell::Cell<bool>>::default())
            });
            let region = done.read(cx).0.clone();
            self.focus_done_pending = true;
            self.focus_done_when_pending(&region, window, cx);
        }
        None
    }

    fn retain_page_focus(&mut self, control_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let button_focus = window.with_id("away-briefing-scroll", |window| {
            window.with_id(std::any::type_name::<Button>(), |window| {
                window.use_keyed_state(control_id.to_owned(), cx, |_, cx| cx.focus_handle())
            })
        });
        let button_focus = button_focus.read(cx).clone();
        if let Some(previous) = self.page_focus.replace(button_focus.clone())
            && previous != button_focus
            && previous.is_focused(window)
        {
            let current = self.page_identity.clone();
            let request = tokio_util::sync::CancellationToken::new();
            if let Some(previous_request) = self.page_focus_request.replace(request.clone()) {
                previous_request.cancel();
            }
            cx.on_next_frame(window, move |view, window, cx| {
                if request.is_cancelled() {
                    return;
                }
                view.page_focus_request = None;
                if Rc::ptr_eq(&current, &view.page_identity) && previous.is_focused(window) {
                    button_focus.focus(window, cx);
                }
            });
        }
    }
}
