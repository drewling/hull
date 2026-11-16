use super::*;
use crate::runtime_data::test_support::{
    occupy_host_read_slots, shutdown_test_host, start_test_host,
};
use crate::seat_view::SeatViewTarget;
use gpui::{Entity, Render, prelude::*};
use std::time::Duration;

struct ChatHarness {
    view: Entity<SeatView>,
}

impl Render for ChatHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

fn mount_chat<'a>(
    cx: &'a mut gpui::TestAppContext,
    data: &crate::runtime_data::RuntimeHostData,
) -> (Entity<SeatView>, &'a mut gpui::VisualTestContext) {
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = cx.add_window_view(|window, cx| ChatHarness {
        view: SeatView::new(data.clone(), target, None, window, cx).unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    (view, window)
}

fn assert_status(window: &mut gpui::VisualTestContext, label: &str) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::Status) && item.label() == Some(label))
        );
    });
}

fn assert_discovery_error(window: &mut gpui::VisualTestContext, view: &Entity<SeatView>) {
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(
            view.read(cx)
                .command_registry
                .as_ref()
                .is_some_and(Result::is_err)
        )
    });
}

fn replace_draft(window: &mut gpui::VisualTestContext, view: &Entity<SeatView>, text: &str) {
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.replace_all(text, window, cx))
        })
    });
}

#[gpui::test]
async fn command_discovery_retries_after_busy_only_when_query_changes(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(
        commands.join("review.md"),
        "---\ndescription: Review changes\n---\nReview work",
    )
    .unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    let guards = occupy_host_read_slots(&data, window).await;
    window.simulate_input("/rev");
    window
        .condition(&view, |view, _| {
            view.command_task.is_none()
                && view.command_registry.as_ref().is_some_and(Result::is_err)
        })
        .await;
    assert_status(window, "Hull is busy. Try searching again.");
    drop(guards);
    assert_discovery_error(window, &view);
    window.simulate_input(" argument");
    assert_discovery_error(window, &view);
    replace_draft(window, &view, "/REV argument");
    assert_discovery_error(window, &view);
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("/review");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label().is_some_and(|label| {
                    label.contains("/review") && label.contains("User command")
                })
            })
        },
    )
    .await;
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}

#[gpui::test]
async fn query_changed_during_busy_discovery_is_retried(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(
        commands.join("review.md"),
        "---\ndescription: Review changes\n---\nReview work",
    )
    .unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    let guards = occupy_host_read_slots(&data, window).await;
    replace_draft(window, &view, "/rev");
    window.update(|_, cx| {
        assert!(
            view.read(cx).command_task.is_some(),
            "first discovery is in flight"
        )
    });
    replace_draft(window, &view, "/review");
    for _ in 0..1000 {
        if window.update(|_, cx| view.read(cx).command_registry.is_some()) {
            break;
        }
        assert!(
            window.executor().tick(),
            "waiting for the initial discovery to fail"
        );
    }
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.command_registry.as_ref().is_some_and(Result::is_err),
            "first discovery failed"
        );
        assert!(
            view.command_task.is_some(),
            "an explicit in-flight query change schedules one retry"
        );
    });
    drop(guards);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label().is_some_and(|label| {
                    label.contains("/review") && label.contains("User command")
                })
            })
        },
    )
    .await;
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}

#[gpui::test]
async fn command_no_matches_are_exposed_as_status(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    window.simulate_input("/definitely-no-match");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    assert_status(window, "No commands or skills match.");
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}
