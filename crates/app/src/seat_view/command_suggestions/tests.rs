use super::*;
use crate::runtime_data::test_support::{
    occupy_host_read_slots, shutdown_test_host, start_test_host,
};
use crate::seat_view::SeatViewTarget;
use gpui::{Entity, Focusable, Render, prelude::*};
use std::time::Duration;

struct ChatHarness {
    view: Entity<SeatView>,
    opened_skills: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Render for ChatHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(
                cx.listener(|this, _: &super::super::OpenSkillsSettings, _, _| {
                    this.opened_skills.set(true);
                }),
            )
            .child(self.view.clone())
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
        let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
            root.path(),
            provider,
        ));
        let route_settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            configured_routes: vec![route_id.clone()],
            route_summaries: vec![ConfiguredRouteSummary {
                enabled: true,
                id: route_id,
                provider_id: "host-wake-test".into(),
                credential_route: None,
                model: "test".into(),
                provider_name: "Scripted",
                oauth_provider: None,
                supports_effort: false,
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
        opened_skills: Default::default(),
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

async fn wait_for_matching_suggestions(
    view: &Entity<SeatView>,
    window: &mut gpui::VisualTestContext,
    expected: &str,
) {
    window
        .condition(view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label().is_some_and(|label| label.contains(expected)))
        },
    )
    .await;
}

fn assert_selected_command_visible(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
    previously_selected: Option<&str>,
) -> String {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let selected = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.ends_with(", selected"))
            })
            .expect("a command remains selected in the accessibility tree");
        let label = selected.label().expect("selected command has a label");
        if let Some(previously_selected) = previously_selected {
            assert_ne!(label, previously_selected);
        }
        let scroll_bounds = view.read(cx).command_scroll.bounds();
        assert!(
            selected.bounds().top() >= scroll_bounds.top()
                && selected.bounds().bottom() <= scroll_bounds.bottom(),
            "selected command was clipped: row={:?}, bounds={scroll_bounds:?}",
            selected.bounds()
        );
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        label.to_owned()
    })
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
async fn command_discovery_retry_keeps_draft_and_returns_focus(cx: &mut gpui::TestAppContext) {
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
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(|window, cx| {
        let target = SeatViewTarget {
            project: None,
            seat: data.hull_seat_id(),
        };
        let view = SeatView::new(data.clone(), target, None, window, cx).unwrap();
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    let guards = occupy_host_read_slots(&data, window).await;
    window.simulate_input("/rev");
    window
        .condition(&view, |view, _| {
            view.command_task.is_none()
                && view.command_registry.as_ref().is_some_and(Result::is_err)
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load commands."))
        },
    )
    .await;
    drop(guards);
    assert_discovery_error(window, &view);
    replace_draft(window, &view, "/REV");
    assert_discovery_error(window, &view);
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        snapshots
            .iter()
            .find(|item| {
                item.visible()
                    && item.label() == Some("Retry")
                    && item
                        .path()
                        .contains(&gpui::ElementId::from("command-discovery-retry"))
            })
            .expect("explicit discovery retry")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/REV");
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        assert!(
            view.command_task.is_some()
                || view.command_registry.as_ref().is_some_and(Result::is_ok),
            "retry must start or complete discovery"
        );
    });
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
    let host = ScriptedHost::new();
    let mut admitted = hull_runtime::testing::run_starts(&host.runtime);
    let (view, window) = mount_chat(cx, &host.data);
    window.simulate_input("/definitely-no-match");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    assert_status(window, "No commands or skills match “definitely-no-match”");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/definitely-no-match");
        assert!(!view.composer_sending);
        assert!(view.pending_sent_drafts.is_empty());
    });
    assert!(matches!(
        admitted.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_status(window, "No commands or skills match “definitely-no-match”");
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains("No commands or skills match")))
        );
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "/definitely-no-match"
        );
    });
    host.shutdown();
}

#[gpui::test]
async fn hidden_slash_menu_does_not_capture_enter_while_history_loads(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let target = SeatViewTarget {
        project: None,
        seat: host.data.hull_seat_id(),
    };
    host.executor.block_on(async {
        let crate::runtime_data::SeatMessageResult::Started(started) = host
            .data
            .send_seat_message(
                target,
                None,
                "Earlier prompt".into(),
                hull_core::RunId::new(),
                None,
            )
            .await
            .unwrap()
        else {
            panic!("host history seed should start");
        };
        started.completion.await.unwrap().unwrap();
    });
    let (observed, release) = crate::transcript::tests::hold_descriptor_read((None, target.seat));
    let (view, window) = mount_chat(cx, &host.data);
    let timeout = window.executor().timer(Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(observed), Box::pin(timeout)).await,
            futures_util::future::Either::Left((Ok(()), _))
        ),
        "history descriptor should reach the held read"
    );
    window.simulate_input("/definitely-no-match");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .transcript
                .read(cx)
                .is_initial_hull_history_pending()
        );
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Manage skills"))
        );
    });
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.update(|_, cx| {
        assert!(
            !view.read(cx).command_enter_pending,
            "hidden menu must not capture Enter"
        );
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "/definitely-no-match"
        );
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    release.send(()).expect("held history read is still active");
    host.shutdown();
}

#[gpui::test]
async fn returning_to_chat_discovers_a_new_skill_without_replacing_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    window.simulate_input("/new");
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    assert_status(window, "No commands or skills match “new”");
    window.update(|_, cx| view.update(cx, |view, cx| view.set_active(false, cx)));
    let installed = root.path().join(".agents/skills/new-skill");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(
        installed.join("SKILL.md"),
        "---\nname: new-skill\ndescription: A local fixture skill\n---\nReview the draft.",
    )
    .unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_active(true, cx);
            assert_eq!(view.editor.read(cx).value(), "/new");
            view.focus_composer(window, cx);
        });
    });
    window.simulate_input("-skill");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label().is_some_and(|label| {
                    label.contains("/new-skill") && label.contains("User skill")
                })
            })
        },
    )
    .await;
    assert_eq!(
        window.update(|_, cx| view.read(cx).editor.read(cx).value().to_string()),
        "/new-skill"
    );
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
async fn stale_command_row_does_not_replace_a_newer_draft(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let (view, window) = mount_chat(cx, &data);
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    let row = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("/hull-team"))
            })
            .unwrap()
            .bounds()
    });
    replace_draft(window, &view, "newer draft");
    window.simulate_click(row.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "newer draft");
        assert!(!view.read(cx).composer_sending);
    });
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}

#[gpui::test]
async fn entering_arguments_does_not_reopen_a_completed_suggestion(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let mut admitted = hull_runtime::testing::run_starts(&host.runtime);
    let (view, window) = mount_chat(cx, &host.data);
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    assert_selected_command_visible(window, &view, None);
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/hull-team ");
        assert!(view.transcript.read(cx).is_empty_hull_chat());
        assert!(!view.composer_sending);
    });
    assert!(matches!(
        admitted.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    window.simulate_input("review the plan");
    window.update(|window, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "/hull-team review the plan"
        );
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Manage skills")),
            "completion must stay closed while typing arguments"
        );
    });
    host.shutdown();
}

#[gpui::test]
async fn footer_escape_restores_the_draft_and_enter_opens_skills(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let target = SeatViewTarget {
        project: None,
        seat: host.data.hull_seat_id(),
    };
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let (harness, window) = cx.add_window_view(|window, cx| ChatHarness {
        view: SeatView::new(host.data.clone(), target, None, window, cx).unwrap(),
        opened_skills: opened.clone(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Manage skills") && item.focused() == Some(true))
        );
        assert!(!items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.ends_with(", selected"))
        }));
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/hull-team");
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        assert_eq!(view.command_dismissed.as_deref(), Some("/hull-team"));
        assert!(!view.composer_sending);
    });
    window.simulate_keystrokes("backspace");
    wait_for_matching_suggestions(&view, window, "/hull-tea").await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Manage skills") && item.focused() == Some(true))
        );
    });
    window.simulate_keystrokes("enter");
    assert!(opened.get(), "Enter opens Skills settings from the footer");
    host.shutdown();
}

#[gpui::test]
async fn arrow_selection_inserts_a_skill_without_sending_or_changing_the_saved_model(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let seat = host.data.hull_seat_id();
    let before = host
        .executor
        .block_on(host.runtime.seat_model_selection(None, seat))
        .unwrap();
    let chosen = hull_core::SeatModelRoute::new("host-wake-test").unwrap();
    let saved = host
        .executor
        .block_on(host.runtime.request_seat_model_change(
            None,
            seat,
            before.selection.revision,
            chosen,
        ))
        .unwrap();
    assert!(saved.current.is_some());
    let mut admitted = hull_runtime::testing::run_starts(&host.runtime);
    let (view, window) = mount_chat(cx, &host.data);
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    window.simulate_keystrokes("down");
    let selected = assert_selected_command_visible(window, &view, None);
    assert!(selected.contains("/hull-team"));
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/hull-team ");
        assert_eq!(view.editor.read(cx).tokens().len(), 1);
        assert!(view.transcript.read(cx).is_empty_hull_chat());
        assert!(matches!(view.current_run, Ok(None)));
        assert!(!view.composer_sending);
    });
    assert_eq!(
        host.executor
            .block_on(host.runtime.seat_model_selection(None, seat))
            .unwrap()
            .selection,
        saved,
        "selecting a skill must leave the explicitly saved model alone"
    );
    window.simulate_keystrokes("backspace");
    window.update(|_, cx| assert!(view.read(cx).editor.read(cx).value().is_empty()));
    window.simulate_keystrokes("secondary-z");
    window.update(|_, cx| {
        let editor = view.read(cx).editor.read(cx);
        assert_eq!(editor.value(), "/hull-team ");
        assert_eq!(editor.tokens().len(), 1);
    });
    assert!(matches!(
        admitted.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    host.shutdown();
}

#[gpui::test]
async fn held_enter_cannot_send_a_selected_command_but_release_allows_fresh_enter(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let mut admitted = hull_runtime::testing::run_starts(&host.runtime);
    let (view, window) = mount_chat(cx, &host.data);
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    window.simulate_keystrokes("down");
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: true,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: enter.clone(),
    });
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

    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| view.editor.read(cx).value().is_empty())
        .await;
    assert!(
        admitted.try_recv().is_ok(),
        "fresh Enter after release sends"
    );
    host.shutdown();
}

#[gpui::test]
async fn plain_enter_sends_when_command_suggestions_are_not_open(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let host = ScriptedHost::new();
    let mut admitted = hull_runtime::testing::run_starts(&host.runtime);
    let (view, window) = mount_chat(cx, &host.data);
    window.simulate_input("Hello Hull");
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    assert!(admitted.try_recv().is_ok(), "plain Enter sends");
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_empty_hull_chat()
        })
        .await;
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    let before = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::MultilineTextInput) && item.focused() == Some(true)
            })
            .unwrap()
            .bounds()
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let after = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::MultilineTextInput) && item.focused() == Some(true)
            })
            .unwrap()
            .bounds();
        assert_eq!(
            before, after,
            "suggestion dismissal keeps the conversation composer in place"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), "/hull-team");
    });
    assert!(
        matches!(
            admitted.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ),
        "dismissal does not send"
    );
    host.shutdown();
}

#[gpui::test]
async fn outside_click_dismisses_suggestions_without_stealing_focus_or_draft(
    cx: &mut gpui::TestAppContext,
) {
    struct Harness {
        view: Entity<SeatView>,
        outside: gpui::FocusHandle,
    }
    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let focus = self.outside.clone();
            div().size_full().child(self.view.clone()).child(
                div()
                    .id("outside-control")
                    .absolute()
                    .top_0()
                    .right_0()
                    .size(gpui::px(28.))
                    .role(gpui::Role::Button)
                    .aria_label("Outside control")
                    .track_focus(&self.outside)
                    .tab_stop(true)
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        focus.focus(window, cx)
                    })
                    .test_support(),
            )
        }
    }
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host = start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = cx.add_window_view(|window, cx| Harness {
        view: SeatView::new(data.clone(), target, None, window, cx).unwrap(),
        outside: cx.focus_handle(),
    });
    let view = window.update(|window, cx| {
        let view = harness.read(cx).view.clone();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        view
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.simulate_input("/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    let (composer, row) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let composer = items
            .iter()
            .find(|item| item.label() == Some("Message Hull"))
            .unwrap()
            .bounds()
            .center();
        let row = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("/hull-team"))
            })
            .unwrap()
            .bounds()
            .center();
        (composer, row)
    });
    window.simulate_click(composer, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("/hull-team"))),
            "clicking composer keeps suggestions"
        );
    });
    window.simulate_click(row, gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "/hull-team ");
        assert!(!view.read(cx).composer_sending);
    });
    replace_draft(window, &view, "/hull-team");
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
    let outside = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Outside control"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(outside, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items.iter().any(|item| item
                .label()
                .is_some_and(|label| label.starts_with("/hull-team"))),
            "outside click dismisses suggestions"
        );
        assert!(
            harness.read(cx).outside.is_focused(window),
            "outside control keeps its focus"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), "/hull-team");
        assert!(!view.read(cx).composer_sending);
    });
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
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
    wait_for_matching_suggestions(&view, window, "/hull-team").await;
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
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.simulate_input("/scroll");
    wait_for_matching_suggestions(&view, window, "/scroll-15").await;
    let composer = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::MultilineTextInput) && item.focused() == Some(true)
            })
            .unwrap()
            .bounds()
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let after = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::MultilineTextInput) && item.focused() == Some(true)
            })
            .unwrap()
            .bounds();
        assert_eq!(
            composer, after,
            "closing suggestions must not reposition the unchanged draft"
        );
    });
    window.simulate_input("x");
    window.simulate_keystrokes("backspace");
    wait_for_matching_suggestions(&view, window, "/scroll-15").await;
    let footer = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Manage skills"))
            .unwrap()
            .bounds()
    });
    let list = window.update(|_, cx| view.read(cx).command_scroll.bounds());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let after = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Manage skills"))
            .unwrap()
            .bounds();
        assert_eq!(
            footer, after,
            "footer remains pinned as command rows scroll"
        );
    });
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
    let selected_before_up = assert_selected_command_visible(window, &view, None);
    window.simulate_keystrokes("up");
    assert_selected_command_visible(window, &view, Some(&selected_before_up));
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(45.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).command_fallback.1.get(),
            "tiny viewport uses the whole-menu fallback"
        );
    });
    window.simulate_keystrokes("down");
    let selected = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let item = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.ends_with(", selected"))
            })
            .unwrap()
            .bounds();
        assert!(
            item.top() >= gpui::px(0.) && item.bottom() <= window.viewport_size().height,
            "keyboard selection is revealed in tiny fallback: {item:?}"
        );
        item
    });
    let popup = window.update(|_, cx| view.read(cx).command_fallback.0.bounds());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: popup.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let after = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.ends_with(", selected"))
            })
            .unwrap()
            .bounds();
        assert!(
            after.top() > selected.top(),
            "opposite wheel movement survives redraw"
        );
    });
    window.simulate_input("-1");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let item = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label.contains("/scroll-10") && label.ends_with(", selected")
                })
            })
            .expect("filtered selection")
            .bounds();
        assert!(
            item.top() >= gpui::px(0.) && item.bottom() <= window.viewport_size().height,
            "filtering reveals the new selection: {item:?}"
        );
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let footer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage skills") && item.focused() == Some(true))
            .expect("footer is focused")
            .bounds();
        assert!(
            footer.top() >= gpui::px(0.) && footer.bottom() <= window.viewport_size().height,
            "focused footer is revealed: {footer:?}"
        );
    });
    drop(view);
    drop(data);
    shutdown_test_host(&mut host);
}
