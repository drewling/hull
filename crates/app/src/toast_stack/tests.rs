use super::{Notice, ToastWindowExt as _};
use gpui::{AppContext as _, Context, Render, Window, div, prelude::*, px, size};

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full()
    }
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
fn one_and_two_line_toasts_keep_fixed_height_and_action_insets(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(600.), px(400.)));
    for message in [
        "Short",
        "This provider sign-in cannot list models. Use a supported connection to browse its catalog.",
    ] {
        window.update(|window, cx| {
            window.push_toast(
                Notice::error()
                    .id::<Empty>()
                    .message(message)
                    .with_dismiss("dismiss-test"),
                cx,
            );
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let pill = window.debug_bounds("hull-toast-pill").unwrap();
        let button = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Dismiss"))
                .unwrap()
                .bounds()
        });
        assert_eq!(pill.size.height, px(48.));
        assert_eq!(button.top() - pill.top(), px(10.));
        assert_eq!(pill.right() - button.right(), px(14.));
        assert_eq!(pill.bottom() - button.bottom(), px(10.));
    }
}

#[gpui::test]
fn persistent_recovery_keeps_retry_and_dismiss_after_plain_notice_expires(
    cx: &mut gpui::TestAppContext,
) {
    use std::{cell::Cell, rc::Rc, time::Duration};
    let clock = cx.executor();
    clock.allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    let called = Rc::new(Cell::new(false));
    let dismissed = Rc::new(Cell::new(false));
    window.update(|window, cx| {
        window.push_toast(Notice::default().message("Plain"), cx);
        let called = called.clone();
        let dismissed = dismissed.clone();
        window.push_toast(
            Notice::error()
                .message("Recovery")
                .action(move |_, _| {
                    let called = called.clone();
                    crate::theme::toast_retry("persistent-retry")
                        .on_click(move |_, _, _| called.set(true))
                })
                .with_dismiss("persistent-dismiss")
                .on_dismiss(move |_, _| dismissed.set(true))
                .persistent(),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    clock.advance_clock(Duration::from_secs(10));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(window.toasts(cx).len(), 1);
    });
    let (retry, dismiss) = window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let bounds = |label| {
            snapshots
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
        };
        (bounds("Retry"), bounds("Dismiss"))
    });
    assert!(!called.get(), "expiry must not invoke recovery");
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    assert!(called.get(), "Retry stays available");
    assert!(!dismissed.get(), "Retry is not explicit dismissal");
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    assert!(dismissed.get(), "Dismiss notifies the owner");
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| assert!(window.toasts(cx).is_empty()));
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
