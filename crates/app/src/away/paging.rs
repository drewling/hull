use super::*;
use crate::components::{ActionSize, ActionVariant, action_button, focus_reveal_region};
use crate::theme::spacing;
use gpui::{StatefulInteractiveElement, Window};
use gpui_component::{Disableable, button::Button};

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
            let focus = window.use_keyed_state("away-more-reveal", cx, |_, cx| {
                (cx.focus_handle(), Rc::<std::cell::Cell<bool>>::default())
            });
            let (focus, was_focused) = focus.read(cx).clone();
            let label = if self.page_loading {
                "Loading more…"
            } else if failure.is_some() {
                "Retry"
            } else {
                "Load more"
            };
            let control_id = format!(
                "away-load-more.{:p}.{:?}",
                Rc::as_ptr(&identity),
                failure.as_ref().map(Rc::as_ptr),
            );
            let button_focus = window.with_id("away-briefing-scroll", |window| {
                window.with_id(std::any::type_name::<Button>(), |window| {
                    window.use_keyed_state(control_id.clone(), cx, |_, cx| cx.focus_handle())
                })
            });
            let button_focus = button_focus.read(cx).clone();
            if let Some(previous) = self.page_focus.replace(button_focus.clone())
                && previous != button_focus
                && previous.is_focused(window)
            {
                let current = self.page_identity.clone();
                cx.on_next_frame(window, move |view, window, cx| {
                    if Rc::ptr_eq(&current, &view.page_identity) && previous.is_focused(window) {
                        button_focus.focus(window, cx);
                    }
                });
            }
            let control = action_button(control_id, ActionVariant::Outline, ActionSize::Small)
                .label(label)
                .disabled(self.page_loading || self.work != Work::Idle || self.briefing_loading)
                .on_click(cx.listener(move |view, _, _, cx| {
                    let same_failure = match (&failure, &view.page_failure) {
                        (Some(shown), Some(current)) => Rc::ptr_eq(shown, current),
                        (None, None) => true,
                        _ => false,
                    };
                    if Rc::ptr_eq(&identity, &view.page_identity) && same_failure {
                        view.load_more(interval, &cursor, cx);
                    }
                }));
            let mut page = div().px(px(spacing::SM)).pt(px(spacing::SM));
            if self.page_failure.is_some() {
                page = page.child(
                    div()
                        .id("away-page-error")
                        .role(gpui::Role::Status)
                        .aria_label("Couldn’t load more updates.")
                        .child("Couldn’t load more updates."),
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
}
