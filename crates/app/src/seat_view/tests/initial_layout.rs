use super::*;
use gpui::px;
use std::time::Duration;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises one compact menu through resizing and dismissal."
)]
async fn compact_model_menu_preserves_draft_and_identity_across_resize(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    use crate::toast_stack::{Notice, ToastLayer, ToastWindowExt as _};
    use gpui::{Focusable as _, Modifiers, point, size};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, _target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let (view, window, _shell_root) =
        crate::shell::chrome_tests::mount_compact_seat_shell(cx, data, seat).await;
    window.update(|window, _| window.activate_window());
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let draft = (0..10)
        .map(|_| "Retained draft line")
        .collect::<Vec<_>>()
        .join("\n");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.replace_all(&draft, window, cx));
        });
        window.push_toast(
            Notice::default()
                .message("Saved notice")
                .with_dismiss("compact-model-test-dismiss")
                .persistent(),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    let overlay = window
        .debug_bounds("compact-chat-notice-overlay")
        .expect("compact notice overlay is mounted");
    assert_eq!(overlay.size.height, px(0.));
    let composer = window.debug_bounds("composer-surface").unwrap();
    assert_eq!(composer.left(), px(72.));
    assert_eq!(composer.size.width, px(664.));
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .real_condition_for(
            &picker,
            Duration::from_secs(5),
            "open model picker with loaded fixture choices",
            |picker, _| {
                picker.open
                    && !picker.is_loading()
                    && picker.menu.borrow().is_some()
                    && picker.choices().iter().any(|choice| {
                        !choice.disabled
                            && matches!(
                                choice.target.as_ref(),
                                Some(
                                    crate::composer_pill::ModelChoiceTarget::Configured(_)
                                        | crate::composer_pill::ModelChoiceTarget::Catalog { .. }
                                )
                            )
                    })
            },
        )
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let (
        notice_count,
        dismisses,
        popup_obstructions,
        toast_nodes,
        content_bounds,
        top_inset,
        flow_host,
    ) = window.update(|window, cx| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let notices = snapshots
            .iter()
            .filter(|item| item.visible() && item.label() == Some("Saved notice"))
            .count();
        let dismisses = snapshots
            .iter()
            .filter(|item| {
                item.label() == Some("Dismiss")
                    && item
                        .path()
                        .contains(&gpui::ElementId::from("compact-model-test-dismiss"))
            })
            .map(|item| (item.visible(), item.bounds()))
            .collect::<Vec<_>>();
        let popup_obstructions = window.popup_obstructions().collect::<Vec<_>>();
        let toast_nodes = snapshots
            .iter()
            .filter(|item| {
                item.label() == Some("Saved notice")
                    || item.label() == Some("Dismiss")
                    || item
                        .path()
                        .contains(&gpui::ElementId::from("compact-model-test-dismiss"))
            })
            .map(|item| {
                (
                    item.label().map(str::to_owned),
                    item.visible(),
                    item.bounds(),
                    format!("{:?}", item.path()),
                )
            })
            .collect::<Vec<_>>();
        let content_bounds = window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .and_then(|root| root.read(cx).content_bounds())
            .expect("shell content bounds");
        (
            notices,
            dismisses,
            popup_obstructions,
            toast_nodes,
            content_bounds,
            ToastLayer::content_insets(window, cx).0,
            ToastLayer::flow_host(window, cx),
        )
    });
    assert_eq!(notice_count, 1, "the AppShell renders one notice");
    assert_eq!(
        dismisses.len(),
        1,
        "one keyed Dismiss is registered; popups={popup_obstructions:?}, nodes={toast_nodes:?}"
    );
    let notice = window
        .debug_bounds("hull-toast-pill")
        .expect("saved notice is visible");
    let compact_overlay = window
        .debug_bounds("compact-chat-notice-overlay")
        .expect("compact notice overlay is mounted");
    assert!(
        dismisses[0].0,
        "the notice action stays reachable; flow_host={flow_host}, content={content_bounds:?}, inset={top_inset:?}, overlay={compact_overlay:?}, popups={popup_obstructions:?}, nodes={toast_nodes:?}"
    );
    assert_eq!(
        notice.top(),
        content_bounds.top() + px(12.),
        "compact toast follows the shell content origin: notice={notice:?}, content={content_bounds:?}, inset={top_inset:?}, overlay={compact_overlay:?}, popups={popup_obstructions:?}, nodes={toast_nodes:?}"
    );
    let old_menu = window.update(|_, cx| picker.read(cx).menu.borrow().as_ref().unwrap().clone());
    let menu_id = old_menu.entity_id();
    let search = window
        .debug_bounds("model-search-row")
        .expect("search is visible");
    let composer = window.debug_bounds("composer-surface").unwrap();
    assert!(
        !notice.intersects(&search),
        "saved notice obscures model-menu search: {notice:?}, {search:?}"
    );
    assert!(
        search.bottom() <= composer.top(),
        "menu search overlaps composer: {search:?}, {composer:?}"
    );
    window.simulate_event(gpui::ScrollWheelEvent {
        position: search.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-500.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let footer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .expect("provider footer remains reachable");
        assert!(footer.visible());
        assert!(
            !notice.intersects(&footer.bounds()),
            "saved notice obscures provider footer: {notice:?}, {:?}",
            footer.bounds()
        );
        assert!(footer.bounds().bottom() <= composer.top());
    });
    window.simulate_resize(size(px(1280.), px(800.)));
    let (shelf, content, (top, bottom), dismiss) = window.update(|window, cx| {
        for _ in 0..4 {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        }
        assert!(picker.read(cx).open);
        let menu = picker.read(cx).menu.borrow().as_ref().unwrap().clone();
        assert_eq!(menu.entity_id(), menu_id);
        assert!(
            menu.focus_handle(cx).contains_focused(window, cx),
            "the open model menu retains focus after resize"
        );
        let shelf = window
            .toast_shelf_bounds(cx)
            .expect("active-seat notice shelf is mounted");
        let root = window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .expect("shell root");
        let content = root
            .read(cx)
            .content_bounds()
            .expect("shell content bounds");
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let notices = snapshots
            .iter()
            .filter(|item| item.visible() && item.label() == Some("Saved notice"))
            .count();
        assert_eq!(notices, 1, "resize keeps one notice in the shell lane");
        let dismisses = snapshots
            .iter()
            .filter(|item| {
                item.visible()
                    && item.label() == Some("Dismiss")
                    && item
                        .path()
                        .contains(&gpui::ElementId::from("compact-model-test-dismiss"))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            dismisses.len(),
            1,
            "resize preserves one keyed Dismiss action"
        );
        let dismiss = dismisses[0].bounds();
        (
            shelf,
            content,
            ToastLayer::content_insets(window, cx),
            dismiss,
        )
    });
    let composer = window
        .debug_bounds("composer-surface")
        .expect("seat composer");
    let search = window
        .debug_bounds("model-search-row")
        .expect("open model search");
    assert!(
        shelf.top() <= content.top() + px(16.),
        "normal-height notice stays in the unpadded shell top band: {shelf:?}, {content:?}"
    );
    assert!(
        shelf.contains(&dismiss.center()),
        "Dismiss {dismiss:?} leaves shelf {shelf:?}"
    );
    assert!(
        !shelf.intersects(&search),
        "notice {shelf:?} covers menu search {search:?}"
    );
    assert!(
        shelf.bottom() + px(12.) <= composer.top(),
        "active-seat notice obscures composer: {shelf:?}, {composer:?}"
    );
    assert!(
        composer.top() >= content.top() + top && composer.bottom() <= content.bottom() - bottom,
        "active-seat composer escapes its reserved viewport: {composer:?}, {content:?}, ({top:?}, {bottom:?})"
    );
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(picker.read(cx).open);
        assert_eq!(
            picker.read(cx).menu.borrow().as_ref().unwrap().entity_id(),
            menu_id
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), draft);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .filter(|item| item.visible() && item.label() == Some("Saved notice"))
                .count(),
            1,
            "returning to compact keeps the same notice without replay"
        );
        assert_eq!(
            snapshots
                .iter()
                .filter(|item| {
                    item.visible()
                        && item.label() == Some("Dismiss")
                        && item
                            .path()
                            .contains(&gpui::ElementId::from("compact-model-test-dismiss"))
                })
                .count(),
            1,
            "returning to compact preserves the keyed action without duplication"
        );
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!picker.read(cx).open);
        assert_eq!(view.read(cx).editor.read(cx).value(), draft);
    });
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open && picker.menu.borrow().is_some()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let current_id = picker.read(cx).menu.borrow().as_ref().unwrap().entity_id();
        assert_ne!(current_id, menu_id, "reopen creates a new menu owner");
        old_menu.update(cx, |_, cx| cx.emit(gpui::DismissEvent));
        window.draw(cx).clear(cx);
        assert!(
            picker.read(cx).open,
            "stale dismissal must not close the reopened menu"
        );
        assert_eq!(
            picker.read(cx).menu.borrow().as_ref().unwrap().entity_id(),
            current_id
        );
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = picker.read(cx).menu.borrow().as_ref().unwrap().clone();
        assert!(
            menu.focus_handle(cx).contains_focused(window, cx),
            "the open menu owns focus before outside dismissal"
        );
    });
    window.simulate_click(point(px(5.), px(5.)), Modifiers::default());
    window.update(|window, cx| {
        let shell = window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .unwrap()
            .read(cx)
            .view()
            .clone()
            .downcast::<crate::shell::AppShell>()
            .unwrap();
        assert_eq!(
            window.focused(cx),
            Some(shell.read(cx).focus_handle.clone())
        );
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            !picker.read(cx).open,
            "outside click dismisses the current menu"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), draft);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .model
                .is_focused(window),
            "outside dismissal on nonfocusable content returns focus to the model chip"
        );
    });
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open && picker.menu.borrow().is_some()
        })
        .await;
    let editor_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = picker.read(cx).menu.borrow().as_ref().unwrap().clone();
        assert!(
            menu.focus_handle(cx).contains_focused(window, cx),
            "the reopened menu owns focus before clicking the editor"
        );
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Message Builder"))
            .expect("composer editor remains reachable")
            .bounds()
    });
    window.simulate_click(editor_bounds.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            !picker.read(cx).open,
            "clicking the editor dismisses the menu"
        );
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "outside dismissal must not steal focus from the clicked editor"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), draft);
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

struct DeferredChat {
    view: Option<Entity<SeatView>>,
    settings_opened: bool,
}

impl Render for DeferredChat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(
                cx.listener(|this, _: &crate::seat_view::OpenProviderSettings, _, cx| {
                    this.settings_opened = true;
                    cx.notify();
                }),
            )
            .children(self.view.iter().cloned())
    }
}

#[gpui::test]
async fn work_plan_failure_reflows_an_open_loading_popover(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = std::sync::Arc::new(ScriptedProvider::new(vec![]));
    let (_runtime, data, target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|_, _| DeferredChat {
        view: None,
        settings_opened: false,
    });
    window.simulate_resize(gpui::size(px(760.), px(200.)));
    window.update(|window, _| window.activate_window());
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let view = window.update(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view
    });
    let trigger = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Show work plan"))
        },
    )
    .await;
    let trigger = trigger
        .iter()
        .find(|item| item.label() == Some("Show work plan"))
        .unwrap()
        .bounds()
        .center();
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).todo_open,
            "work plan must be open during loading"
        );
        let todo = view.read(cx).todo_view.as_ref().unwrap().read(cx);
        assert_eq!(todo.minimum_chrome_height(), 112.);
        assert!(
            !todo.fallback_scroll.1.get(),
            "loading has enough side room"
        );
    });
    let panel = window
        .debug_bounds("seat-work-plan-panel")
        .expect("open work plan panel");
    assert!(
        window.update(|window, _| {
            window
                .popup_obstructions()
                .any(|bounds| bounds.intersects(&panel))
        }),
        "work plan must report its bounds to compact notice placement"
    );
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE seats SET todo_items_json='invalid' WHERE id=?1",
            [target.seat.to_string()],
        )
        .unwrap();
    drop(connection);
    drop(guards);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Retry loading the work plan"))
        },
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let todo = view.read(cx).todo_view.as_ref().unwrap().read(cx);
        assert_eq!(todo.minimum_chrome_height(), 112.);
        assert!(
            !todo.fallback_scroll.1.get(),
            "failure fits without fallback (trigger {trigger:?}, viewport {:?})",
            window.viewport_size()
        );
    });
    let mut reached = false;
    for _ in 0..20 {
        reached = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            let Some(retry) = items.iter().find(|item| {
                item.label() == Some("Retry loading the work plan") && item.focused() == Some(true)
            }) else {
                return false;
            };
            let bounds = retry.bounds();
            assert!(
                bounds.top() >= px(0.) && bounds.bottom() <= window.viewport_size().height,
                "focused Retry must be visible: {bounds:?}"
            );
            true
        });
        if reached {
            break;
        }
    }
    assert!(reached, "Retry remains keyboard reachable");
    window.simulate_resize(gpui::size(px(760.), px(90.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let retry = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label() == Some("Retry loading the work plan") && item.focused() == Some(true)
            })
            .unwrap();
        assert!(
            retry.bounds().top() >= px(0.)
                && retry.bounds().bottom() <= window.viewport_size().height,
            "focused Retry must stay visible after shrinking: {:?}",
            retry.bounds()
        );
    });
    let panel = window.update(|_, cx| {
        let todo = view.read(cx).todo_view.as_ref().unwrap().read(cx);
        assert!(
            todo.fallback_scroll.0.offset().y < px(0.),
            "focused Retry must scroll the fallback"
        );
        todo.fallback_scroll.0.bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: panel.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let todo = view.read(cx).todo_view.as_ref().unwrap().read(cx);
        assert_eq!(
            todo.fallback_scroll.0.offset().y,
            px(0.),
            "wheel can return to the header"
        );
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let todo = view.read(cx).todo_view.as_ref().unwrap().read(cx);
        assert_eq!(
            todo.fallback_scroll.0.offset().y,
            px(0.),
            "redraw must not undo the wheel"
        );
    });
}

fn fixture() -> (
    TempDir,
    tokio::runtime::Runtime,
    Runtime,
    RuntimeProjectData,
) {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(hull_runtime::open_project_free_host_runtime(
            root.path(),
            environment,
        ))
        .unwrap()
        .runtime;
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "scratch",
        root.path().to_owned(),
    );
    (root, executor, runtime, data)
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Initial load, draft focus and a later refresh are one mounted scenario."
)]
async fn hull_composer_waits_for_initial_history_before_connect_can_be_clicked(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, executor, runtime, data) = fixture();
    let target = SeatViewTarget {
        project: None,
        seat: data.host_data().hull_seat_id(),
    };
    let (harness, window) = cx.add_window_view(|_, _| DeferredChat {
        view: None,
        settings_opened: false,
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let view = window.update(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        view
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Connect a provider")),
            "loading must not expose a moving Connect action"
        );
    });
    window.simulate_input("draft retained");
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "draft retained");
        assert!(
            !view.read(cx).composer_sending,
            "keyboard send waits for history"
        );
    });
    drop(guards);
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Connect a provider"))
        },
    )
    .await;
    let connect = snapshots
        .iter()
        .find(|item| item.label() == Some("Connect a provider"))
        .unwrap()
        .bounds();
    window.simulate_input("after loading");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "draft retainedafter loading"
        );
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|window, cx| {
        let transcript = view.read(cx).transcript.clone();
        transcript.update(cx, |transcript, cx| {
            transcript.refresh_from_durable_event(cx)
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let refreshed = items
            .iter()
            .find(|item| item.label() == Some("Connect a provider"))
            .expect("reload keeps Connect");
        assert_eq!(
            refreshed.bounds(),
            connect,
            "reload must not move the actionable composer"
        );
    });
    drop(guards);
    window.simulate_click(connect.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert!(harness.read(cx).settings_opened));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn late_model_selection_failure_keeps_the_editor_under_the_pointer(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, executor, runtime, data) = fixture();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: data.host_data().hull_seat_id(),
    };
    let (harness, window) = cx.add_window_view(|_, _| DeferredChat {
        view: None,
        settings_opened: false,
    });
    let view = window.update(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| {
            !picker.is_loading() && picker.menu_status().is_some()
        })
        .await;
    window.run_until_parked();
    window.simulate_keystrokes("tab");
    let point = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let input = snapshots
            .iter()
            .find(|item| item.label() == Some("Message Hull"))
            .unwrap();
        assert_eq!(input.focused(), Some(false));
        let bounds = input.bounds();
        gpui::point(
            bounds.center().x,
            bounds.origin.y + bounds.size.height - gpui::px(2.),
        )
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point, Modifiers::default());
    window.simulate_input("keep this draft");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
        assert!(!view.read(cx).composer_sending);
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The same mounted failure and retry must retain the composer."
)]
async fn failed_initial_history_shows_retry_without_guessing_an_empty_chat(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, executor, runtime, data) = fixture();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: data.host_data().hull_seat_id(),
    };
    let (root_view, window) = cx.add_window_view(|window, cx| {
        let harness = cx.new(|_| DeferredChat {
            view: None,
            settings_opened: false,
        });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<DeferredChat>()
            .unwrap()
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let view = window.update(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Connect a provider"))
        );
    });
    drop(guards);
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    // Wait for the history failure and its retry action.
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            let labelled = |text: &str| {
                items
                    .iter()
                    .any(|item| item.label().is_some_and(|label| label.contains(text)))
            };
            labelled("Load Hull chat history before sending") && labelled("Retry")
        },
    )
    .await;
    assert!(
        snapshots.iter().any(|item| item.disabled() == Some(true)
            && item
                .label()
                .is_some_and(|label| label.contains("Load Hull chat history before sending"))),
        "history failure must explain why sending is unavailable"
    );
    let editor = snapshots
        .iter()
        .find(|item| item.label() == Some("Message Hull"))
        .unwrap()
        .bounds();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("keep this draft");
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
        assert!(!view.read(cx).composer_sending);
    });
    // The model error also shows a "Retry" above the transcript; the history retry is the lower one.
    let retry = snapshots
        .iter()
        .filter(|item| item.label() == Some("Retry"))
        .map(|item| item.bounds())
        .max_by(|a, b| f32::from(a.origin.y).total_cmp(&f32::from(b.origin.y)))
        .unwrap();
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.simulate_click(retry.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| {
        assert!(
            !view.read(cx).transcript.read(cx).is_empty_hull_chat(),
            "failed history is not a known-empty chat"
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            items
                .iter()
                .find(|item| item.label() == Some("Message Hull"))
                .unwrap()
                .bounds(),
            editor,
            "retry does not relocate the composer"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
        assert!(
            items.iter().any(|item| item.disabled() == Some(true)
                && item
                    .label()
                    .is_some_and(|label| label.contains("Load Hull chat history before sending"))),
            "retry must keep sending unavailable until success"
        );
    });
    drop(guards);
    let transcript = window.update(|_, cx| view.read(cx).transcript.clone());
    window
        .condition(&transcript, |transcript, _| {
            crate::transcript::tests::has_load_error(transcript)
        })
        .await;
    let (_recovered_root, recovered_executor, recovered_runtime, recovered_data) = fixture();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(recovered_data.host_data(), target, None, window, cx)
                .unwrap();
        })
    });
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(retry.center(), Modifiers::default());
    window
        .condition(&transcript, |transcript, _| transcript.is_empty_hull_chat())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(!items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("Load Hull chat history before sending"))
        }));
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
    });
    recovered_executor
        .block_on(recovered_runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The keyboard send crosses a deliberately held initial history read."
)]
async fn keyboard_send_waits_for_initial_history_even_when_a_provider_is_ready(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Response")]));
    let (runtime, data, _, _, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider.clone());
    let target = SeatViewTarget {
        project: None,
        seat: runtime.hull_seat_id(),
    };
    let (observed, release) = crate::transcript::tests::hold_descriptor_read((None, target.seat));
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(data.host_data(), target, None, window, cx).unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    let timeout = window.executor().timer(Duration::from_secs(5));
    match futures_util::future::select(Box::pin(observed), Box::pin(timeout)).await {
        futures_util::future::Either::Left((Ok(()), _)) => {}
        _ => panic!("initial history did not reach its gate"),
    }
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).submission_blocker().is_none()
                        && picker.read(cx).first_load_blocker().is_none()
                })
                && !view.provider_recovery_blocks_send_now(cx)
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Wait for history");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .value()
                .contains("Wait for history")
        );
        assert!(!view.read(cx).composer_sending);
    });
    assert_eq!(
        provider.request_count(),
        0,
        "pending history must not start a run"
    );
    release.send(()).unwrap();
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |_, _| provider.request_count() == 1)
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "A persisted host run must resolve before exposing composer actions."
)]
async fn existing_hull_history_opens_with_composer_in_the_transcript_layout(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Earlier response")]));
    let (runtime, data, project_target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let target = SeatViewTarget {
        project: None,
        seat: runtime.hull_seat_id(),
    };
    executor.block_on(async {
        let crate::runtime_data::SeatMessageResult::Started(started) = data
            .host_data()
            .send_seat_message(target, None, "Earlier prompt".into(), RunId::new(), None)
            .await
            .unwrap()
        else {
            panic!("host run should start");
        };
        started.completion.await.unwrap().unwrap();
    });
    let (root_view, window) = cx.add_window_view(|window, cx| {
        let harness = cx.new(|_| DeferredChat {
            view: None,
            settings_opened: false,
        });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<DeferredChat>()
            .unwrap()
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let view = window.update(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Send message"))
        );
    });
    drop(guards);
    let transcript = window.update(|_, cx| view.read(cx).transcript.clone());
    window
        .condition(&transcript, |transcript, _| {
            crate::transcript::tests::settled_copy_target(transcript, "Earlier response").is_some()
        })
        .await;
    window.update(|window, cx| {
        assert!(!view.read(cx).transcript.read(cx).is_empty_hull_chat());
        assert!(
            !view
                .read(cx)
                .transcript
                .read(cx)
                .is_hull_history_unresolved()
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Review priorities: What needs my attention?"))
        );
    });
    let (observed, release) = crate::transcript::tests::hold_descriptor_read((None, target.seat));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                data.host_data(),
                project_target,
                Some((data.clone(), seat)),
                window,
                cx,
            )
            .unwrap();
            view.set_target(data.host_data(), target, None, window, cx)
                .unwrap();
        })
    });
    let timeout = window.executor().timer(Duration::from_secs(5));
    match futures_util::future::select(Box::pin(observed), Box::pin(timeout)).await {
        futures_util::future::Either::Left((Ok(()), _)) => {}
        _ => panic!("returning to Hull did not restart its history read"),
    }
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .transcript
                .read(cx)
                .is_initial_hull_history_pending()
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Send message"))
        );
    });
    release.send(()).unwrap();
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
