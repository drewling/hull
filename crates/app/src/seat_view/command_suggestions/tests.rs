use super::*;
use crate::runtime_data::test_support::{
    occupy_host_read_slots, shutdown_test_host, start_test_host,
};
use crate::seat_view::SeatViewTarget;
use gpui::{Entity, Focusable, Render, prelude::*};
use std::time::Duration;

struct ChatHarness {
    view: Entity<SeatView>,
}

impl Render for ChatHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

struct ScriptedHost {
    _root: tempfile::TempDir,
    runtime: hull_runtime::Runtime,
    executor: tokio::runtime::Runtime,
    data: crate::runtime_data::RuntimeHostData,
}

impl ScriptedHost {
    fn new() -> Self {
        use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, RouteId};

        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let route_id = RouteId::from("host-wake-test");
        let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![
            hull_runtime::testing::text_turn("Hull replied"),
        ]));
        let runtime =
            crate::runtime_data::test_support::scripted_host_runtime(root.path(), provider);
        let route_settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            configured_routes: vec![route_id.clone()],
            route_summaries: vec![ConfiguredRouteSummary {
                id: route_id,
                provider_id: "host-wake-test".into(),
                credential_route: None,
                model: "test".into(),
                provider_name: "Scripted",
                oauth_provider: None,
                allows_keyless: true,
                has_credential_metadata: false,
            }],
            ..Default::default()
        };
        runtime
            .set_initial_host_provider_route_settings(route_settings.clone())
            .unwrap();
        let data = crate::runtime_data::RuntimeHostData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            hull_core::ProjectId::new(),
            route_settings,
        );
        Self {
            _root: root,
            runtime,
            executor,
            data,
        }
    }

    fn shutdown(self) {
        self.executor
            .block_on(self.runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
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

#[gpui::test]
async fn builtin_hull_skill_shortcut_appears_in_suggestions(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    window.simulate_input("/hull-team");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label().is_some_and(|label| {
                    label.contains("/hull-team") && label.contains("Hull skill")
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
async fn arrow_selection_inserts_a_hull_skill_without_sending_and_plain_enter_sends(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let mut admitted = host.runtime.subscribe_run_admitted();
    let (view, window) = mount_chat(cx, &host.data);
    window.simulate_input("/hull-team");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.contains("/hull-team"))
            })
        },
    )
    .await;
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("/hull-team") && label.ends_with(", selected"))
        }));
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/hull-team ");
        assert!(view.transcript.read(cx).is_empty_hull_chat());
        assert!(matches!(view.current_run, Ok(None)));
        assert!(!view.composer_sending);
    });
    assert!(matches!(
        admitted.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    window.simulate_keystrokes("cmd-a");
    window.simulate_input("Hello Hull");
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    assert!(
        admitted.try_recv().is_ok(),
        "plain Enter outside the popup sends"
    );
    host.shutdown();
}

#[gpui::test]
async fn escape_dismisses_suggestions_without_changing_the_draft(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    window.simulate_input("/hull-team");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.contains("/hull-team"))
            })
        },
    )
    .await;
    window.simulate_keystrokes("down");
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(!items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("/hull-team"))
        }));
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/hull-team");
        assert!(matches!(view.current_run, Ok(None)));
        assert!(!view.composer_sending);
    });
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}

#[gpui::test]
async fn arrow_navigation_keeps_the_selected_command_in_the_scroll_view(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    for index in 0..16 {
        std::fs::write(
            commands.join(format!("scroll-{index:02}.md")),
            format!("---\ndescription: Scroll command {index}\n---\nPrompt"),
        )
        .unwrap();
    }
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    window.simulate_input("/scroll");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.contains("/scroll-15"))
            })
        },
    )
    .await;
    let count = window.update(|_, cx| {
        let Some(Ok(registry)) = view.read(cx).command_registry.as_ref() else {
            return 0;
        };
        command_suggestion_indices(registry, "scroll").len()
    });
    assert_eq!(count, 16, "the fixture provides sixteen matching commands");
    for _ in 0..count {
        window.simulate_keystrokes("down");
    }
    let selected_before_up = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find_map(|item| {
                item.label()
                    .filter(|label| label.ends_with(", selected"))
                    .map(str::to_owned)
            })
            .expect("Down selects a command in the accessibility tree")
    });
    window.simulate_keystrokes("up");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let selected = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.ends_with(", selected"))
            })
            .expect("Up keeps a command selected in the accessibility tree");
        assert_ne!(selected.label(), Some(selected_before_up.as_str()));
        let bounds = view.read(cx).command_scroll.bounds();
        assert!(
            selected.bounds().top() >= bounds.top()
                && selected.bounds().bottom() <= bounds.bottom(),
            "selected command was clipped: row={:?}, bounds={bounds:?}",
            selected.bounds()
        );
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}
