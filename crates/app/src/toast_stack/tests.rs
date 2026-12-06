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
        let hit_scope = self.scope.clone();
        let content_scope = self.scope.clone();
        div()
            .size_full()
            .child(
                gpui_component::popover::Popover::new("scope-test")
                    .trigger(
                        crate::components::action_button(
                            "scope-trigger",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Default,
                        )
                        .label("Open")
                        .track_focus(&self.trigger),
                    )
                    .associated_focus(self.scope.focus())
                    .outside_interaction(move |event, window, _| hit_scope.contains(event, window))
                    .content(move |_, _, cx| {
                        content_scope.attach(cx.weak_entity());
                        div()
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
        let popover = view
            .read(cx)
            .scope
            .popover
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .unwrap();
        popover.update(cx, |state, cx| state.dismiss(window, cx));
        assert!(
            other.is_focused(window),
            "dismissal must not steal newer focus"
        );
    });
}

struct DeferredClipProbe(std::rc::Rc<std::cell::Cell<usize>>);

impl Render for DeferredClipProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let calls = self.0.clone();
        div().size_full().child(
            div().relative().size(px(100.)).overflow_hidden().child(
                gpui::deferred(
                    div()
                        .id("clipped-action")
                        .absolute()
                        .top(px(80.))
                        .w(px(100.))
                        .h(px(40.))
                        .on_click(move |_, _, _| calls.set(calls.get() + 1)),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY)
                .preserve_content_mask(),
            ),
        )
    }
}

#[gpui::test]
fn deferred_owned_action_does_not_receive_clicks_outside_its_clip(cx: &mut gpui::TestAppContext) {
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let (_, window) = cx.add_window_view({
        let calls = calls.clone();
        move |_, _| DeferredClipProbe(calls)
    });
    window.simulate_resize(size(px(200.), px(200.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(gpui::point(px(50.), px(110.)), Default::default());
    assert_eq!(calls.get(), 0, "clipped area must not accept input");
    window.simulate_click(gpui::point(px(50.), px(90.)), Default::default());
    assert_eq!(calls.get(), 1, "visible area must remain interactive");
}

#[gpui::test]
fn toast_timeout_starts_when_shown_and_replacement_gets_its_own_deadline(
    cx: &mut gpui::TestAppContext,
) {
    use super::{Key, ToastManager, ToastMotion, ToastOptions, ToastTransitionStatus};
    use std::time::Duration;
    struct Recovery;
    let now = cx.executor().now();
    let key = Key::Typed(std::any::TypeId::of::<Recovery>(), None);
    let mut manager = ToastManager::new(ToastMotion::sonner());
    let options = ToastOptions::default();
    let mut delayed_first_frame = ToastManager::new(ToastMotion::sonner());
    delayed_first_frame.push(key.clone(), "delayed", options, now);
    assert!(
        delayed_first_frame
            .advance(now + Duration::from_secs(20), false)
            .ending
            .is_empty()
    );
    delayed_first_frame.start_timeout(&key, Duration::from_secs(8), now + Duration::from_secs(20));
    assert_eq!(
        delayed_first_frame
            .advance(now + Duration::from_secs(28), false)
            .ending,
        vec![key.clone()]
    );
    let other = Key::Typed(std::any::TypeId::of::<u8>(), None);
    manager.push(key.clone(), "old", options, now);
    manager.push(other.clone(), "unreplaced", options, now);
    manager.start_timeout(&key, Duration::from_secs(8), now);
    manager.start_timeout(&other, Duration::from_secs(8), now);
    assert!(
        manager
            .advance(now + Duration::from_secs(7), false)
            .ending
            .is_empty()
    );
    manager.push(key.clone(), "new", options, now + Duration::from_secs(7));
    manager.start_timeout(&key, Duration::from_secs(8), now + Duration::from_secs(7));
    assert_eq!(
        manager.advance(now + Duration::from_secs(8), false).ending,
        vec![other]
    );
    assert_eq!(manager.get(&key), Some(&"new"));
    let advance = manager.advance(now + Duration::from_secs(15), false);
    assert_eq!(advance.ending, vec![key.clone()]);
    assert_eq!(
        manager.iter().next().unwrap().2,
        ToastTransitionStatus::Ending
    );
    assert_eq!(manager.get(&key), Some(&"new"));
}
