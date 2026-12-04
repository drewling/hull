use super::{Notice, ToastWindowExt as _};
use gpui::{AppContext as _, Context, Render, Window, div, prelude::*, px, size};

struct ToastTypeProbe;

impl Render for ToastTypeProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .font_family("Inter")
            .children([0., 12., 13.].map(|size| {
                div()
                    .debug_selector(move || format!("toast-type-{size}"))
                    .child(
                        crate::components::action_button(
                            format!("probe-{size}"),
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .label("Details")
                        .when(size > 0., |button| button.text_size(px(size))),
                    )
            }))
    }
}

#[gpui::test]
fn toast_action_honors_explicit_text_size(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| ToastTypeProbe);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let default = window.debug_bounds("toast-type-0").unwrap();
    let small = window.debug_bounds("toast-type-12").unwrap();
    let body = window.debug_bounds("toast-type-13").unwrap();
    assert_eq!(default.size.width, body.size.width);
    assert!(small.size.width < body.size.width, "{small:?} vs {body:?}");
    assert_eq!(small.size.height, px(28.));
    assert_eq!(body.size.height, px(28.));
}

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full()
    }
}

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
                            crate::components::ActionVariant::Outline,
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
                            crate::components::ActionVariant::Outline,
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

struct HeadingHost;

impl Render for HeadingHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::base::{ElementExt as _, Root};
        div()
            .relative()
            .size_full()
            .on_prepaint(|bounds, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| {
                        root.set_content_bounds(bounds, cx);
                        root.begin_content_obstruction();
                    });
                }
            })
            .child(
                div().absolute().top(px(12.)).left(px(160.)).child(
                    crate::components::page_title("While you were away")
                        .debug_selector(|| "notice-test-heading".into()),
                ),
            )
            .on_prepaint(|_, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| root.finish_content_obstruction(cx));
                }
            })
            .children(super::ToastLayer::overlay(window, cx))
    }
}

#[gpui::test]
fn notice_reports_only_fully_visible_message(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| HeadingHost);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(760.), px(480.)));
    let short = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = short.clone();
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("Installing /tmp/skill")
                .on_full_message(move |_, _| observed.set(true)),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    assert!(!short.get(), "entering notice must not report presentation");
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(short.get(), "fully visible message must be reported");
    let long = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = long.clone();
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message(format!("Installing /tmp/{}", "long-path/".repeat(100)))
                .on_full_message(move |_, _| observed.set(true)),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!long.get(), "truncated message must not be reported");
}

#[gpui::test]
fn top_notice_uses_free_band_without_moving_heading(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| HeadingHost);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let before = window.debug_bounds("notice-test-heading").unwrap();
    window.update(|window, cx| {
        window.push_toast(Notice::error().message("Couldn’t load items."), cx);
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let heading = window.debug_bounds("notice-test-heading").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert_eq!(heading, before);
    assert!(
        !shelf.intersects(&heading),
        "the shelf uses an available band before covering the heading"
    );
}

struct CrowdedActionableHost;

impl Render for CrowdedActionableHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::base::{ElementExt as _, Root};
        div()
            .relative()
            .size_full()
            .on_prepaint(|bounds, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| {
                        root.set_content_bounds(bounds, cx);
                        root.begin_content_obstruction();
                    });
                }
            })
            .children([0., 80., 160., 240., 320., 400.].map(|top| {
                div()
                    .absolute()
                    .top(px(top))
                    .left_0()
                    .w_full()
                    .h(px(80.))
                    .on_prepaint(Root::observe_actionable_bounds)
                    .child(
                        crate::components::action_button(
                            format!("crowded-action-{top}"),
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .label("Action"),
                    )
            }))
            .on_prepaint(|_, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| root.finish_content_obstruction(cx));
                }
            })
            .children(super::ToastLayer::overlay(window, cx))
    }
}

#[gpui::test]
fn crowded_actionables_keep_toast_visible_without_moving_content(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| CrowdedActionableHost);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let (content_before, actionables_before) = window.update(|window, cx| {
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let root = root.read(cx);
        (
            root.content_bounds().unwrap(),
            root.actionable_bounds().to_vec(),
        )
    });
    assert!(actionables_before.len() >= 6);
    assert!(
        actionables_before
            .iter()
            .any(|bounds| bounds.top() == content_before.top())
    );
    assert!(
        actionables_before
            .iter()
            .any(|bounds| bounds.bottom() == content_before.bottom())
    );
    window.update(|window, cx| {
        window.push_toast(Notice::error().message("Couldn’t load models."), cx);
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let shelf = window
        .debug_bounds("hull-toasts-flow-scroll")
        .expect("crowded content still presents feedback");
    let (content_after, actionables_after) = window.update(|window, cx| {
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let root = root.read(cx);
        (
            root.content_bounds().unwrap(),
            root.actionable_bounds().to_vec(),
        )
    });
    assert_eq!(content_after, content_before);
    assert_eq!(actionables_after, actionables_before);
    assert!(
        shelf.top() >= content_after.top() && shelf.bottom() <= content_after.bottom(),
        "fallback remains within the window: {shelf:?}"
    );
    assert!(
        actionables_after
            .iter()
            .any(|bounds| shelf.intersects(bounds)),
        "fallback overlaps controls only because no action-free band exists"
    );
}

struct NoticeObstructionHost;

impl Render for NoticeObstructionHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::base::{ElementExt as _, Root};
        div()
            .size_full()
            .on_prepaint(|bounds, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| {
                        root.set_content_bounds(bounds, cx);
                        root.begin_content_obstruction();
                    });
                }
            })
            .child(
                div().absolute().left(px(112.)).top(px(425.)).child(
                    gpui_component::popover::Popover::new("notice-obstruction")
                        .notice_obstruction()
                        .trigger(
                            crate::components::action_button(
                                "open-notice-obstruction",
                                crate::components::ActionVariant::Outline,
                                crate::components::ActionSize::Default,
                            )
                            .label("Open menu"),
                        )
                        .content(|_, _, _| div().w(px(282.)).h(px(126.))),
                ),
            )
            .on_prepaint(|_, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| root.finish_content_obstruction(cx));
                }
            })
            .children(super::ToastLayer::overlay(window, cx))
    }
}

#[gpui::test]
fn notice_shelf_avoids_an_opted_in_popup_without_moving_it(cx: &mut gpui::TestAppContext) {
    use std::time::Duration;
    let clock = cx.executor();
    clock.allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| NoticeObstructionHost);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let trigger = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open menu"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, Default::default());
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let popup = window.update(|window, _| window.popup_obstructions().next().unwrap());
    window.update(|window, cx| {
        window.push_toast(Notice::error().message("Couldn’t load models."), cx);
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
        assert_eq!(window.popup_obstructions().next(), Some(popup));
    });
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(
        shelf.bottom() + px(12.) <= popup.top() || shelf.top() >= popup.bottom() + px(12.),
        "shelf {shelf:?}, popup {popup:?}"
    );
    window.simulate_click(trigger, Default::default());
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
        assert!(window.popup_obstructions().next().is_none());
    });
    let restored = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert_eq!(restored.top(), px(12.));
}

struct OverlappingPopover {
    scope: super::ToastScope,
}

impl Render for OverlappingPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hit_scope = self.scope.clone();
        let content_scope = self.scope.clone();
        div()
            .size_full()
            .child(
                gpui_component::popover::Popover::new("overlap-popover")
                    .trigger(
                        crate::components::action_button(
                            "overlap-trigger",
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .label("Open"),
                    )
                    .associated_focus(self.scope.focus())
                    .outside_interaction(move |event, window, _| hit_scope.contains(event, window))
                    .content(move |_, _, cx| {
                        content_scope.attach(cx.weak_entity());
                        div()
                            .debug_selector(|| "overlap-content".into())
                            .w(px(580.))
                            .h(px(360.))
                    }),
            )
            .children(super::ToastLayer::overlay(window, cx))
    }
}

#[gpui::test]
fn owned_toast_action_receives_pointer_over_its_popover(cx: &mut gpui::TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    cx.update(crate::theme::init_test_app);
    let calls = Rc::new(Cell::new(0));
    let scope = cx.update(super::ToastScope::new);
    let (_, window) = cx.add_window_view({
        let scope = scope.clone();
        move |window, cx| {
            let content = cx.new(|_| OverlappingPopover { scope });
            gpui_kit::base::Root::new(content, window, cx)
        }
    });
    window.simulate_resize(size(px(600.), px(400.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(gpui::point(px(14.), px(14.)), Default::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        window.push_toast(
            Notice::error().message("Failed").scoped(scope).action({
                let calls = calls.clone();
                move |_, _| {
                    let calls = calls.clone();
                    crate::theme::toast_retry("overlap-retry")
                        .on_click(move |_, _, _| calls.set(calls.get() + 1))
                }
            }),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry") && shelf.contains(&item.bounds().center()))
            .unwrap()
            .bounds()
            .center()
    });
    let popover = window.debug_bounds("overlap-content").unwrap();
    assert!(
        shelf.contains(&retry),
        "retry {retry:?} must be visible in {shelf:?}"
    );
    assert!(
        popover.contains(&retry),
        "retry {retry:?} must overlap {popover:?}"
    );
    window.simulate_click(retry, Default::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(calls.get(), 1);
    assert!(window.debug_bounds("overlap-content").is_some());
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
fn notice_stays_inside_window_on_entry_and_after_settling(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.push_toast(
            Notice::error().content(|| {
                div()
                    .debug_selector(|| "bottom-notice-content".into())
                    .h(px(80.))
                    .child("Some sources couldn't load")
                    .into_any_element()
            }),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let first = window
        .debug_bounds("bottom-notice-content")
        .expect("notice content");
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let settled = window
        .debug_bounds("bottom-notice-content")
        .expect("settled notice content");
    let viewport = window.update(|window, _| window.viewport_size());
    assert!(
        first.bottom() <= viewport.height && settled.bottom() <= viewport.height,
        "first bottom {:?}, settled bottom {:?}, viewport {:?}",
        first.bottom(),
        settled.bottom(),
        viewport.height
    );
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

#[gpui::test]
fn repeated_keyed_errors_replace_the_notice_in_the_single_top_host(cx: &mut gpui::TestAppContext) {
    struct Discovery;
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(600.), px(400.)));
    window.update(|window, cx| {
        for _ in 0..2 {
            window.push_toast(
                Notice::error()
                    .id::<Discovery>()
                    .message("Could not load models")
                    .with_dismiss("dismiss-discovery"),
                cx,
            );
        }
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        assert_eq!(window.toasts(cx).len(), 1);
    });
    let pill = window.debug_bounds("hull-toast-pill").unwrap();
    assert!(
        pill.center().y < px(200.),
        "toast must be in the upper half: {pill:?}"
    );
}

#[gpui::test]
fn text_only_notice_keeps_twenty_point_content_insets(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(600.), px(400.)));
    window.update(|window, cx| {
        window.push_toast(Notice::error().message("Couldn’t read the file."), cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let pill = window.debug_bounds("hull-toast-pill").unwrap();
    let message = window.debug_bounds("hull-toast-message").unwrap();
    assert_eq!(message.left() - pill.left(), px(20.));
    assert_eq!(pill.right() - message.right(), px(20.));
}

#[gpui::test]
fn notices_keep_one_line_and_fixed_action_insets(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(600.), px(400.)));
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .id::<Empty>()
                .message("Short")
                .with_dismiss("dismiss-test"),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let pill = window.debug_bounds("hull-toast-pill").unwrap();
    let message_bounds = window.debug_bounds("hull-toast-message").unwrap();
    assert_eq!(message_bounds.left() - pill.left(), px(20.));
    assert!(message_bounds.size.height <= px(18.));
    let button = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    assert_eq!(pill.size.height, px(48.));
    assert_eq!(button.top() - pill.top(), px(10.));
    assert_eq!(pill.right() - button.right(), px(10.));
    assert_eq!(pill.bottom() - button.bottom(), px(10.));
}

#[gpui::test]
fn long_notice_stays_one_line_with_accessible_actions(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| HeadingHost), window, cx)
    });
    window.simulate_resize(size(px(600.), px(400.)));
    let message = "Keymap error. Defaults active; reopen after fixing.";
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .message(message)
                .action(|_, _| crate::theme::toast_retry("long-notice-retry"))
                .with_dismiss("long-notice-dismiss"),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let pill = window.debug_bounds("hull-toast-pill").unwrap();
    let message_bounds = window.debug_bounds("hull-toast-message").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let (retry, dismiss, full_message_visible) = window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        (
            snapshots
                .iter()
                .find(|item| {
                    item.visible()
                        && item.label() == Some("Retry")
                        && pill.contains(&item.bounds().center())
                })
                .unwrap()
                .bounds(),
            snapshots
                .iter()
                .find(|item| {
                    item.visible()
                        && item.label() == Some("Dismiss")
                        && pill.contains(&item.bounds().center())
                })
                .unwrap()
                .bounds(),
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some(message)),
        )
    });
    assert_eq!(message_bounds.size.height, px(18.));
    assert!(shelf.size.height >= pill.size.height);
    assert!(
        full_message_visible,
        "the accessible recovery message stays complete"
    );
    for button in [&retry, &dismiss] {
        assert!(button.left() >= pill.left() && button.right() <= pill.right());
        assert!(
            button.top() >= pill.top() && button.bottom() <= pill.bottom(),
            "button {button:?} outside pill {pill:?}"
        );
    }
}

#[gpui::test]
fn actionable_and_plain_toasts_expire_without_running_the_action(cx: &mut gpui::TestAppContext) {
    use std::{cell::Cell, rc::Rc, time::Duration};
    let clock = cx.executor();
    clock.allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    let called = Rc::new(Cell::new(false));
    window.update(|window, cx| {
        window.push_toast(Notice::default().message("Plain"), cx);
        let called = called.clone();
        window.push_toast(
            Notice::error().message("Recovery").action(move |_, _| {
                let called = called.clone();
                crate::theme::toast_retry("test-retry").on_click(move |_, _, _| called.set(true))
            }),
            cx,
        );
    });
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    clock.advance_clock(Duration::from_secs(7));
    window.run_until_parked();
    window.update(|window, cx| assert_eq!(window.toasts(cx).len(), 2));
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        assert!(
            window
                .toasts(cx)
                .iter()
                .all(|notice| notice.read(cx).status == Some(super::ToastTransitionStatus::Ending))
        )
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| assert!(window.toasts(cx).is_empty()));
    assert!(!called.get(), "expiry must not invoke recovery");
}
