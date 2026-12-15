use super::Notice;
use gpui::{AppContext as _, Context, Render, Window, div, prelude::*, px, size};

struct ScopedPopoverHarness {
    scope: super::ToastScope,
    trigger: gpui::FocusHandle,
    other: gpui::FocusHandle,
    notice: gpui::Entity<Notice>,
}

impl Render for ScopedPopoverHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        let content_scope = self.scope.clone();
        div()
            .size_full()
            .child(
                gpui_component::popover::Popover::new("scope-test")
                    .overlay_closable(false)
                    .trigger(
                        crate::components::action_button(
                            "scope-trigger",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Default,
                        )
                        .label("Open")
                        .track_focus(&self.trigger),
                    )
                    .content(move |_, _, cx| {
                        content_scope
                            .popover_content(cx)
                            .debug_selector(|| "scope-popover".into())
                            .size(px(60.))
                    }),
            )
            .child(div().track_focus(&self.other).size(px(1.)))
            .child(
                div()
                    .absolute()
                    .top(px(150.))
                    .left(px(100.))
                    .w(px(350.))
                    .child(self.notice.clone()),
            )
    }
}

#[gpui::test]
fn scoped_toast_retry_and_escape_remain_in_popover_scope(cx: &mut gpui::TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    cx.update(crate::theme::init_test_app);
    let clicks = Rc::new(Cell::new(0));
    let (view, window) = cx.add_window_view({
        let clicks = clicks.clone();
        move |_, cx| {
            let scope = super::ToastScope::new(cx);
            let notice = cx.new(|_| {
                Notice::error()
                    .message("Failed")
                    .standalone()
                    .scoped(scope.clone())
                    .action(move |_, _| {
                        let clicks = clicks.clone();
                        crate::components::action_button(
                            "scope-retry",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Default,
                        )
                        .label("Retry")
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                    })
            });
            ScopedPopoverHarness {
                scope,
                trigger: cx.focus_handle(),
                other: cx.focus_handle(),
                notice,
            }
        }
    });
    window.simulate_resize(size(px(600.), px(400.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let trigger = view.read(cx).trigger.clone();
        trigger.focus(window, cx);
    });
    let trigger = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, Default::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("scope-popover").is_some());
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(retry, Default::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(clicks.get(), 1);
    assert!(window.debug_bounds("scope-popover").is_some());
    window.update(|window, cx| {
        let focus = view.read(cx).scope.focus().clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(view.read(cx).trigger.is_focused(window));
    });
    assert!(window.debug_bounds("scope-popover").is_none());

    window.simulate_click(trigger, Default::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let other = view.read(cx).other.clone();
        other.focus(window, cx);
    });
    window.simulate_click(gpui::point(px(550.), px(350.)), Default::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let other = &view.read(cx).other;
        assert!(
            other.is_focused(window),
            "dismissal must not steal newer focus"
        );
    });
    assert!(window.debug_bounds("scope-popover").is_none());
}

#[gpui::test]
fn front_toast_covers_the_transcript_outside_native_glass(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|_, _| Notice {
        front: true,
        ..Notice::default()
            .message("Edited transcript text will be kept. Send remains a separate action.")
    });
    window.simulate_resize(size(px(440.), px(120.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        // Test windows have no AppKit layer to cut through to.
        let radius = super::TOAST_RADIUS * window.scale_factor();
        assert!(window.painted_quads().iter().any(|quad| {
            quad.corner_radii.top_left.0 == radius
                && quad
                    .background
                    .as_solid()
                    .is_some_and(|color| color.is_opaque())
        }));
    });
}
