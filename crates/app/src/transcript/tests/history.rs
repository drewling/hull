use super::super::{OlderRunLoadState, TranscriptHistoryLoadState, TranscriptPageLoadState};
use super::*;
use crate::{runtime_data::RuntimeProjectData, seat_view::SeatViewTarget};
use gpui::AppContext as _;
use hull_core::{ProjectId, SeatId, TranscriptCursor};
use hull_runtime::Runtime;

fn mount_host_history(
    cx: &mut gpui::TestAppContext,
    host: crate::runtime_data::RuntimeHostData,
    target: SeatViewTarget,
) -> (gpui::Entity<TranscriptView>, &mut gpui::VisualTestContext) {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| TranscriptView::new(host, target, "Hull".into(), None, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted transcript");
    (view, window)
}

fn open_seeded_host_history(
    root: &std::path::Path,
) -> (
    tokio::runtime::Runtime,
    crate::runtime_data::RuntimeHostData,
) {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(Runtime::open_local(root)).unwrap();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime,
        executor.handle().clone(),
    );
    (executor, host)
}

#[gpui::test]
async fn history_error_toast_retry_is_inert_after_seat_deactivation(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::ToastWindowExt as _;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| TranscriptView::new(host, target, "Hull".into(), None, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.history_load_state = TranscriptHistoryLoadState::NotLoaded;
            view.error = Some("Couldn’t load transcript.");
            view.error_owner = std::sync::Arc::new(());
            view.sync_error_toast(cx);
            cx.notify();
        })
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(window.toasts(cx).len(), 1);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load transcript."))
        );
        let retry = items
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center();
        use gpui::InputEvent as _;
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, cx| view.set_active(false, cx));
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(view.read(cx).load_task.is_none());
        assert_eq!(view.read(cx).error, Some("Couldn’t load transcript."));
    });
}

#[gpui::test]
async fn empty_transcript_loading_states_have_one_named_status(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    let run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.history_load_state = TranscriptHistoryLoadState::Loading;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let statuses: Vec<_> = items
            .iter()
            .filter(|item| item.role() == Some(gpui::Role::Status))
            .filter_map(|item| item.label())
            .collect();
        assert_eq!(statuses, ["Loading this seat…"]);
        view.update(cx, |view, cx| {
            view.history_load_state = TranscriptHistoryLoadState::Loaded;
            view.run = Some(run);
            view.loaded_runs.push(super::super::LoadedTranscriptRun {
                metadata: hull_runtime::SeatTranscriptRun {
                    run,
                    state: None,
                    task: None,
                    user_messages: vec![],
                },
                descriptor_index: 0,
                next_cursor: None,
                fragment_cursor: None,
                fragment_assembly: None,
                page_load_state: TranscriptPageLoadState::LoadingNextPage,
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let statuses: Vec<_> = items
            .iter()
            .filter(|item| item.role() == Some(gpui::Role::Status))
            .filter_map(|item| item.label())
            .collect();
        assert_eq!(statuses, ["Loading next page"]);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Loading transcript entries…")
                    && item.role() != Some(gpui::Role::Status)
                    && item.visible()),
            "the existing entries row remains visible without a second status"
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Loading next page") && item.visible()),
            "the continuation status remains visible"
        );
    });
}

#[gpui::test]
async fn internal_system_messages_in_history_are_not_displayed(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let system = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Internal system prompt".into(),
        }],
    );
    let answer = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "Visible answer".into(),
        }],
    );
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.loaded_runs.push(super::super::LoadedTranscriptRun {
                metadata: hull_runtime::SeatTranscriptRun {
                    run,
                    state: None,
                    task: None,
                    user_messages: vec![],
                },
                descriptor_index: 0,
                next_cursor: None,
                fragment_cursor: None,
                fragment_assembly: None,
                page_load_state: TranscriptPageLoadState::LoadingFirstPage,
            });
            view.accept_content_page(
                run,
                None,
                hull_core::TranscriptPage {
                    project: None,
                    run,
                    high_water_sequence: Some(2),
                    blocks: vec![
                        TranscriptMessageBlock {
                            sequence: 1,
                            message: system.clone(),
                            committed_at: None,
                        },
                        TranscriptMessageBlock {
                            sequence: 2,
                            message: answer.clone(),
                            committed_at: None,
                        },
                    ],
                    fragment: None,
                    next_cursor: None,
                },
                cx,
            )
            .unwrap();
            assert!(
                view.rows
                    .iter()
                    .any(|row| row.message().id() == answer.id())
            );
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label.contains("Internal system prompt")
                    || label.contains("from System")))
        );
        assert!(
            !view
                .read(cx)
                .rows
                .iter()
                .any(|row| row.message().id() == system.id())
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Seeds both history sources and checks them in one mounted transcript."
)]
async fn a_committed_task_prompt_is_shown_once(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (_executor, host) = open_seeded_host_history(root.path());
    let run = RunId::new();
    let relayed = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Review the plan".into(),
        }],
    )
    .with_sender_label("Hull".into());
    let distinct = Message::new(MessageId::new(), Role::User, relayed.content().to_vec())
        .with_sender_label("Hull".into());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let metadata = hull_runtime::SeatTranscriptRun {
                run,
                state: None,
                task: Some(hull_core::TaskId::new()),
                user_messages: vec![relayed.clone()],
            };
            view.insert_loaded_run(metadata, 0, cx);
            let blocks = [relayed.clone(), distinct.clone()]
                .into_iter()
                .zip(1..)
                .map(|(message, sequence)| TranscriptMessageBlock {
                    sequence,
                    message,
                    committed_at: None,
                })
                .collect();
            view.accept_content_page(
                run,
                None,
                hull_core::TranscriptPage {
                    project: None,
                    run,
                    high_water_sequence: Some(2),
                    blocks,
                    fragment: None,
                    next_cursor: None,
                },
                cx,
            )
            .unwrap();
            assert!(
                view.rows
                    .iter()
                    .any(|row| row.message().id() == distinct.id())
            );
        })
    });
    window.update(|window, cx| {
        assert!(view.read(cx).error.is_none(), "{:?}", view.read(cx).error);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .filter(|item| item.label().is_some_and(
                    |label| label.starts_with("Copy message ") && label.ends_with(" from Hull")
                ))
                .count(),
            2,
            "one relayed prompt and one distinct message with the same text"
        );
    });
}

fn paged_history_turns() -> Vec<hull_runtime::testing::Turn> {
    use hull_runtime::testing::{text_turn, tool_calls_turn};
    // Each tool result is one transcript record, so the reply falls on the second page.
    let ids: Vec<_> = (0..50).map(|index| format!("read-{index}")).collect();
    let calls: Vec<_> = ids
        .iter()
        .map(|id| (id.as_str(), "todo", serde_json::json!({"action": "read"})))
        .collect();
    vec![tool_calls_turn(&calls), text_turn("end of reply")]
}

fn send_host_history(
    root: &std::path::Path,
    turns: &[(RunId, &str)],
    reply: &str,
) -> (
    tokio::runtime::Runtime,
    crate::runtime_data::RuntimeHostData,
) {
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    let provider = ScriptedProvider::new(turns.iter().map(|_| text_turn(reply)).collect());
    send_host_history_with_provider(root, turns, provider)
}

fn send_host_history_with_provider(
    root: &std::path::Path,
    turns: &[(RunId, &str)],
    provider: hull_runtime::testing::ScriptedProvider,
) -> (
    tokio::runtime::Runtime,
    crate::runtime_data::RuntimeHostData,
) {
    use hull_runtime::{DeliverSeatMessageInput, RouteId, SeatMessageExecution};
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async {
        let runtime = crate::runtime_data::test_support::scripted_host_runtime(
            root,
            std::sync::Arc::new(provider),
        )
        .await;
        for &(run, prompt) in turns {
            let handle = runtime
                .send_to_seat_with_cancellation(
                    DeliverSeatMessageInput {
                        seat: runtime.hull_seat_id(),
                        message: Message::new(
                            MessageId::new(),
                            Role::User,
                            vec![ContentBlock::Text {
                                text: prompt.into(),
                            }],
                        ),
                        execution: SeatMessageExecution {
                            run,
                            work: None,
                            route: RouteId::from("host-wake-test"),
                            max_output_tokens: None,
                        },
                    },
                    tokio_util::sync::CancellationToken::new(),
                )
                .await
                .unwrap();
            handle.completion.await.unwrap().unwrap();
        }
        runtime
    });
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime,
        executor.handle().clone(),
    );
    (executor, host)
}

fn admitted_host_run(
    executor: &tokio::runtime::Runtime,
    host: &crate::runtime_data::RuntimeHostData,
) -> crate::runtime_data::StartedRun {
    use hull_runtime::{DeliverSeatMessageInput, RouteId, SeatMessageExecution};
    let run = RunId::new();
    let handle = executor
        .block_on(host.runtime.send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: host.runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "new run".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("host-wake-test"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        ))
        .unwrap();
    let admitted = executor.block_on(handle.admitted).unwrap().unwrap();
    let (sender, completion) = tokio::sync::oneshot::channel();
    drop(executor.spawn(async move {
        let result = handle
            .completion
            .await
            .unwrap()
            .map(|()| hull_core::RunState::Completed);
        drop(sender.send(result));
    }));
    crate::runtime_data::StartedRun {
        project: admitted.project,
        task: admitted.task,
        owner: admitted.owner,
        run: admitted.run,
        attempt: admitted.attempt,
        tool_activity: None,
        provisional: crate::runtime_data::RunProvisionalReceiver::PerRun(handle.deltas),
        completion,
    }
}

#[gpui::test]
async fn failed_refresh_keeps_sent_host_message_visible(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let (_executor, host) = send_host_history(
        root.path(),
        &[(run, "Keep this sent message")],
        "Acknowledged",
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = mount_host_history(test_cx, host.clone(), target);
    window
        .condition(&view, |view, _| !view.rows.is_empty())
        .await;
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_run_content(run, cx)));
    window
        .condition(&view, |view, _| view.error.is_some())
        .await;
    window.update(|_, cx| {
        assert!(
            view.read(cx)
                .rows
                .iter()
                .any(|row| row.run == run && row.message().role() == Role::User)
        );
    });
    drop(guards);
    let mut focused = false;
    for _ in 0..30 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            focused = gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true));
        });
        if focused {
            break;
        }
    }
    assert!(focused, "Retry is keyboard reachable");
    window.update(|window, cx| {
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        window.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).toolbar_focus.is_focused(window),
            "retry hands focus to mounted toolbar"
        );
    });
    window
        .condition(&view, |view, _| {
            view.error.is_none()
                && view.loaded_runs.iter().any(|loaded| {
                    loaded.metadata.run == run
                        && loaded.page_load_state == TranscriptPageLoadState::Loaded
                })
        })
        .await;
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_run_content(run, cx)));
    window
        .condition(&view, |view, _| view.error.is_some())
        .await;
    drop(guards);
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("failed refresh offers pointer Retry")
            .bounds()
    });
    let focus_before_pointer = window.update(|window, cx| window.focused(cx));
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(
            window.focused(cx),
            focus_before_pointer,
            "pointer Retry keeps the existing focus"
        );
    });
    window
        .condition(&view, |view, _| {
            view.error.is_none()
                && view.loaded_runs.iter().any(|loaded| {
                    loaded.metadata.run == run
                        && loaded.page_load_state == TranscriptPageLoadState::Loaded
                })
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .rows
                .iter()
                .filter(|row| row.run == run && row.message().role() == Role::User)
                .count(),
            1
        );
    });
}

#[gpui::test]
async fn failed_first_page_keeps_retry_visible_when_older_history_was_requested(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (_executor, host) = send_host_history(
        root.path(),
        &[
            (RunId::new(), "older message"),
            (RunId::new(), "newer message"),
        ],
        "Acknowledged",
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (observed, release) = super::hold_descriptor_read((None, target.seat));
    let (view, window) = mount_host_history(test_cx, host.clone(), target);
    observed.await.unwrap();
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    release.send(()).unwrap();
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
        })
        .await;
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    window
        .condition(&view, |view, _| view.error.is_some())
        .await;
    drop(guards);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(view.read(cx).is_hull_history_unresolved());
        assert!(view.read(cx).rows.is_empty());
        let items = gpui_kit::base::test_support::snapshots(window);
        let retries: Vec<_> = items
            .iter()
            .filter(|item| item.visible() && item.label() == Some("Retry"))
            .map(|item| item.path())
            .collect();
        assert_eq!(
            retries.len(),
            1,
            "failed initial page Retry controls: {retries:?}"
        );
        assert_eq!(
            view.read(cx).older_run_load_state,
            super::super::OlderRunLoadState::Idle,
            "do not replace the initial-page error by starting an older page"
        );
    });
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.error.is_some(),
            "automatic underfill must retain first-page Retry"
        );
        assert_eq!(
            view.older_run_load_state,
            OlderRunLoadState::Idle,
            "automatic underfill must not replace failed first page"
        );
    });
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("first-page Retry remains available")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.error.is_none() && !view.rows.is_empty()
        })
        .await;
}

#[gpui::test]
async fn failing_to_load_an_older_run_keeps_initial_hull_history_resolved(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let older = RunId::new();
    let newer = RunId::new();
    let (executor, host) = send_host_history(
        root.path(),
        &[(older, "older message"), (newer, "newer message")],
        "Acknowledged",
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = mount_host_history(test_cx, host.clone(), target);
    window
        .condition(&view, |view, _| {
            view.rows.iter().any(|row| row.run == newer)
        })
        .await;
    window.update(|_, cx| assert!(!view.read(cx).is_hull_history_unresolved()));
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    executor
        .block_on(host.runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(guards);
    window
        .condition(&view, |view, _| view.error.is_some())
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(
                !view.is_hull_history_unresolved(),
                "an older-page error must not revoke the known initial history"
            );
            let error = view.error;
            view.request_older_run(cx);
            assert!(matches!(
                view.older_run_load_state,
                OlderRunLoadState::Retry { .. }
            ));
            assert_eq!(
                view.error, error,
                "automatic paging must keep Retry available"
            );
            view.refresh_from_durable_event(cx);
        });
    });
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::NotLoaded && view.error.is_some()
        })
        .await;
    let (observed, release) = super::hold_descriptor_read((None, target.seat));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("descriptor Retry")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    observed.await.unwrap();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.history_load_state,
            TranscriptHistoryLoadState::Loading,
            "Retry must read the failed descriptors first"
        );
        assert!(matches!(
            view.older_run_load_state,
            OlderRunLoadState::Retry { .. }
        ));
        assert!(
            view.rows.iter().any(|row| row.run == newer),
            "loaded transcript remains visible"
        );
    });
    release.send(()).unwrap();
}

#[gpui::test]
async fn older_transcript_retry_loads_the_failed_run(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let older = RunId::new();
    let newer = RunId::new();
    let (_executor, host) = send_host_history(
        root.path(),
        &[(older, "older message"), (newer, "newer message")],
        "Acknowledged",
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = mount_host_history(test_cx, host.clone(), target);
    window
        .condition(&view, |view, _| {
            view.rows.iter().any(|row| row.run == newer)
        })
        .await;
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    window
        .condition(&view, |view, _| {
            matches!(view.older_run_load_state, OlderRunLoadState::Retry { .. })
        })
        .await;
    let older_error = window.update(|_, cx| view.read(cx).error);
    drop(guards);
    let (observed, release) = super::hold_descriptor_read((None, target.seat));
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_from_durable_event(cx)));
    observed.await.unwrap();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).history_load_state,
            TranscriptHistoryLoadState::Loading
        )
    });
    release.send(()).unwrap();
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
                && matches!(view.older_run_load_state, OlderRunLoadState::Retry { .. })
                && view.error == older_error
        })
        .await;
    let (observed, release) = super::hold_descriptor_read((None, target.seat));
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_from_durable_event(cx)));
    observed.await.unwrap();
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    release.send(()).unwrap();
    window
        .condition(&view, |view, _| {
            view.error.is_some()
                && view.loaded_runs.iter().any(|loaded| {
                    loaded.metadata.run == newer
                        && loaded.page_load_state == TranscriptPageLoadState::NotLoaded
                })
        })
        .await;
    drop(guards);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("newer content Retry")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.condition(&view, |view, _| {
        view.loaded_runs.iter().any(|loaded| loaded.metadata.run == newer && loaded.page_load_state == TranscriptPageLoadState::Loaded)
            && matches!(view.older_run_load_state, OlderRunLoadState::Retry { run, .. } if run == older)
            && view.error == older_error
    }).await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("older history Retry")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.error.is_none() && view.rows.iter().any(|row| row.run == older)
        })
        .await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The real transcript load and interrupted view action form one regression."
)]
async fn starting_run_during_older_page_load_keeps_history_recoverable(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let older = RunId::new();
    let newer = RunId::new();
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let provider = hull_runtime::testing::ScriptedProvider::new(vec![
        hull_runtime::testing::text_turn("Acknowledged"),
        hull_runtime::testing::text_turn("Acknowledged"),
        hull_runtime::testing::text_turn("new response"),
    ])
    .with_gate_at_call(
        2,
        std::sync::Arc::new(tokio::sync::Notify::new()),
        release.clone(),
    );
    let (executor, host) = send_host_history_with_provider(
        root.path(),
        &[(older, "older message"), (newer, "newer message")],
        provider,
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
                && view.rows.iter().any(|row| row.run == newer)
        })
        .await;
    let started = admitted_host_run(&executor, &host);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.request_older_run(cx);
            assert!(view.loaded_runs.iter().any(|run| run.metadata.run == older
                && run.page_load_state == TranscriptPageLoadState::LoadingFirstPage));
            view.attach_started_run(started, cx);
        })
    });
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
                && !view
                    .loaded_runs
                    .iter()
                    .any(|run| run.page_load_state.is_loading())
        })
        .await;
    window.update(|_, cx| {
        assert!(
            view.read(cx).error.is_none(),
            "start refresh error: {:?}",
            view.read(cx).error
        )
    });
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == older && message_text(row.message()) == "older message")
        })
        .await;
    release.notify_one();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The paged transcript and interrupted view action form one regression."
)]
async fn starting_run_during_next_page_load_preserves_cursor(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let old = RunId::new();
    let prompt = "page prompt";
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut turns = paged_history_turns();
    let gate_at = turns.len();
    turns.push(hull_runtime::testing::text_turn("new response"));
    let provider = hull_runtime::testing::ScriptedProvider::new(turns).with_gate_at_call(
        gate_at,
        std::sync::Arc::new(tokio::sync::Notify::new()),
        release.clone(),
    );
    let (executor, host) = send_host_history_with_provider(root.path(), &[(old, prompt)], provider);
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.loaded_runs.iter().any(|run| {
                run.metadata.run == old
                    && run.next_cursor.is_some()
                    && run.page_load_state == TranscriptPageLoadState::Loaded
            })
        })
        .await;
    let started = admitted_host_run(&executor, &host);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_next_page(cx);
            assert!(view.loaded_runs.iter().any(|run| run.metadata.run == old
                && run.page_load_state == TranscriptPageLoadState::LoadingNextPage));
            view.attach_started_run(started, cx);
        })
    });
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
                && !view
                    .loaded_runs
                    .iter()
                    .any(|run| run.page_load_state.is_loading())
        })
        .await;
    window.update(|_, cx| {
        assert!(
            view.read(cx).error.is_none(),
            "start refresh error: {:?}",
            view.read(cx).error
        )
    });
    window.update(|_, cx| view.update(cx, |view, cx| view.load_next_page(cx)));
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == old && message_text(row.message()).ends_with("end of reply"))
        })
        .await;
    release.notify_one();
}

#[gpui::test]
async fn stale_load_next_cannot_page_replaced_cursor_or_host(test_cx: &mut gpui::TestAppContext) {
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let (_executor, host) = send_host_history_with_provider(
        root.path(),
        &[(run, "page prompt")],
        hull_runtime::testing::ScriptedProvider::new(paged_history_turns()),
    );
    let (_root_b, _runtime_b, _executor_b, data_b) =
        crate::runtime_data::test_support::local_project_fixture();
    let host_b = data_b.host_data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.current_cursor().is_some() && !view.current_page_state().is_loading()
        })
        .await;
    let (original, fragment, next) = window.update(|_, cx| {
        let view = view.read(cx);
        let original = view.current_cursor().unwrap();
        let loaded = view
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == original.run())
            .unwrap();
        (original, loaded.fragment_cursor, loaded.next_cursor)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let load = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.visible() && matches!(item.label(), Some("Load next page" | "Load next chunk"))
            })
            .expect("continuation action")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, _| {
            let loaded = view
                .loaded_runs
                .iter_mut()
                .find(|loaded| loaded.metadata.run == original.run())
                .unwrap();
            loaded.fragment_cursor = None;
            loaded.next_cursor = Some(hull_core::TranscriptCursor::new(
                original.project(),
                original.run(),
                Some(999),
                1000,
            ));
        });
        window.dispatch_event(
            MouseUpEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            !view.read(cx).current_page_state().is_loading(),
            "stale continuation must not page a replacement cursor"
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            let loaded = view
                .loaded_runs
                .iter_mut()
                .find(|loaded| loaded.metadata.run == original.run())
                .unwrap();
            loaded.fragment_cursor = fragment;
            loaded.next_cursor = next;
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, _| view.data = host_b.clone());
        window.dispatch_event(
            MouseUpEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            !view.read(cx).current_page_state().is_loading(),
            "stale continuation must not page a replacement host"
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, _| view.data = host.clone());
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, _| view.target.seat = SeatId::new());
        window.dispatch_event(
            MouseUpEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            !view.read(cx).current_page_state().is_loading(),
            "stale continuation must not page a replacement target"
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, _| view.target = target);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            MouseUpEvent {
                position: load.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            view.read(cx).current_page_state().is_loading(),
            "fresh continuation starts the displayed page"
        );
    });
}

#[gpui::test]
async fn stale_load_next_cannot_retry_a_failed_transcript_page(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let (_executor, host) = send_host_history_with_provider(
        root.path(),
        &[(run, "page prompt")],
        hull_runtime::testing::ScriptedProvider::new(paged_history_turns()),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = mount_host_history(test_cx, host.clone(), target);
    window
        .condition(&view, |view, _| {
            view.current_cursor().is_some() && !view.current_page_state().is_loading()
        })
        .await;
    let cursor = window.update(|_, cx| view.read(cx).current_cursor());
    let guards = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let load = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.visible() && matches!(item.label(), Some("Load next page" | "Load next chunk"))
            })
            .expect("continuation action")
            .bounds()
    });
    window.simulate_click(load.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.current_page_state() == TranscriptPageLoadState::FailedNextPage
                && view.error.is_some()
        })
        .await;
    drop(guards);
    let unloaded_run = RunId::new();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let mut metadata = view.loaded_runs[0].metadata.clone();
            metadata.run = unloaded_run;
            view.insert_loaded_run(metadata, 0, cx);
            let error = view.error;
            view.load_next_page(cx);
            assert_eq!(
                view.error, error,
                "a stale continuation action must not clear Retry"
            );
            assert_eq!(
                view.current_cursor(),
                cursor,
                "failed cursor remains intact"
            );
            assert_eq!(
                view.current_page_state(),
                TranscriptPageLoadState::FailedNextPage
            );
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("continuation Retry")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.error.is_none()
                && !view.current_page_state().is_loading()
                && view.current_cursor() != cursor
        })
        .await;
    window.update(|_, cx| {
        assert!(view.read(cx).loaded_runs.iter().any(|loaded| {
            loaded.metadata.run == unloaded_run
                && loaded.page_load_state == TranscriptPageLoadState::NotLoaded
        }));
    });
}

#[gpui::test]
async fn empty_hull_chat_invites_a_conversation(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.history_load_state == super::super::TranscriptHistoryLoadState::Loaded
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Start a conversation with Hull."))
        );
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn durable_event_during_empty_descriptor_read_loads_the_new_run(
    test_cx: &mut gpui::TestAppContext,
) {
    held_descriptor_read_reloads_new_run(test_cx, DescriptorCase::Empty).await;
}

#[gpui::test]
async fn durable_event_during_existing_descriptor_read_finishes_page_and_refreshes_descriptors(
    test_cx: &mut gpui::TestAppContext,
) {
    held_descriptor_read_reloads_new_run(test_cx, DescriptorCase::Existing).await;
}

#[gpui::test]
async fn completing_run_during_descriptor_read_does_not_cancel_the_read(
    test_cx: &mut gpui::TestAppContext,
) {
    held_descriptor_read_reloads_new_run(test_cx, DescriptorCase::Completion).await;
}

enum DescriptorCase {
    Empty,
    Existing,
    Completion,
}

#[expect(
    clippy::too_many_lines,
    reason = "The real Runtime runs, held descriptor snapshot, and visible reload form one regression journey."
)]
async fn held_descriptor_read_reloads_new_run(
    test_cx: &mut gpui::TestAppContext,
    case: DescriptorCase,
) {
    let with_prior_run = !matches!(case, DescriptorCase::Empty);
    let finish_during_read = matches!(case, DescriptorCase::Completion);
    use hull_runtime::{
        ProviderId, ProviderRegistration, Route, RouteId, SeatMessageExecution,
        testing::{ScriptedProvider, text_turn},
    };
    use std::sync::Arc;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_with_providers(
            root.path(),
            vec![Route::new(
                RouteId::from("local"),
                ProviderId::from("fixture"),
                "https://example.invalid",
                "fixture",
                None,
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("fixture"),
                name: "fixture".into(),
                adapter: Arc::new(ScriptedProvider::new(if with_prior_run {
                    vec![text_turn("earlier result"), text_turn("late result")]
                } else {
                    vec![text_turn("late result")]
                })),
            }],
        ))
        .unwrap();
    let mut prior_changes = runtime.subscribe_changes();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = hull_core::TaskId::new();
    let prior_task = hull_core::TaskId::new();
    let prior_run = RunId::new();
    let seat_snapshot = executor.block_on(async {
        runtime
            .create_project(project, "Race".into(), root.path().into())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        if with_prior_run {
            runtime
                .create_task(project, prior_task, "Earlier work".into(), seat)
                .await
                .unwrap();
            runtime
                .generate(
                    seat,
                    SeatMessageExecution {
                        run: prior_run,
                        work: Some((hull_core::Scope::of_project(project), prior_task)),
                        route: RouteId::from("local"),
                        max_output_tokens: Some(32),
                    },
                    vec![Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Earlier task".into(),
                        }],
                    )],
                    None,
                )
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    match prior_changes.recv().await {
                        Ok(hull_runtime::RuntimeChange::Run(event))
                            if event.run == prior_run
                                && event.state == Some(hull_core::RunState::Completed) =>
                        {
                            break;
                        }
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            panic!("runtime changes closed before the prior run completed")
                        }
                    }
                }
            })
            .await
            .expect("prior scripted run completes before the next response");
        }
        runtime
            .create_task(project, task, "Work".into(), seat)
            .await
            .unwrap();
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .into_iter()
            .find(|item| item.seat == seat)
            .unwrap()
    });
    let data =
        RuntimeProjectData::for_test(runtime.clone(), executor.handle().clone(), project, "Race");
    let host = data.host_data();
    let mut changes = host.subscribe_changes();
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let initial_gate =
        (!finish_during_read).then(|| super::hold_descriptor_read((Some(project), seat)));
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(
            host,
            target,
            "Worker".into(),
            Some(&seat_snapshot),
            window,
            cx,
        )
    });
    let (started, release) = if finish_during_read {
        window
            .condition(&view, |view, _| {
                view.rows.iter().any(|row| {
                    row.run == prior_run && message_text(row.message()).contains("earlier result")
                })
            })
            .await;
        let gate = super::hold_descriptor_read((Some(project), seat));
        window.update(|_, cx| view.update(cx, |view, cx| view.refresh_from_durable_event(cx)));
        gate
    } else {
        initial_gate.unwrap()
    };
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(started), Box::pin(timeout)).await,
            futures_util::future::Either::Left((Ok(()), _))
        ),
        "descriptor snapshot was held"
    );
    if finish_during_read {
        window.update(|_, cx| {
            view.update(cx, |view, cx| view.finish_run_stream(target, prior_run, cx))
        });
        release.send(()).unwrap();
        window
            .condition(&view, |view, _| {
                view.history_load_state == super::super::TranscriptHistoryLoadState::Loaded
                    && view.rows.iter().any(|row| {
                        row.run == prior_run
                            && message_text(row.message()).contains("earlier result")
                    })
            })
            .await;
        return;
    }
    let run = RunId::new();
    executor
        .block_on(runtime.generate(
            seat,
            SeatMessageExecution {
                run,
                work: Some((hull_core::Scope::of_project(project), task)),
                route: RouteId::from("local"),
                max_output_tokens: Some(32),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "New task".into(),
                }],
            )],
            None,
        ))
        .unwrap();
    // Await this run's terminal event before releasing the descriptor gate.
    let completed = async {
        loop {
            match changes.recv().await {
                Ok(hull_runtime::RuntimeChange::Run(event))
                    if event.run == run && event.state == Some(hull_core::RunState::Completed) =>
                {
                    return true;
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
            }
        }
    };
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(completed), Box::pin(timeout)).await,
            futures_util::future::Either::Left((true, _))
        ),
        "the Runtime turn completes before the descriptor gate is released"
    );
    window.update(|_, cx| {
        view.update(cx, |view, cx| view.refresh_from_durable_event(cx));
        assert!(settled_copy_target(view.read(cx), "late result").is_none());
    });
    release.send(()).unwrap();
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    let visible = window.condition(&view, |view, _| {
        settled_copy_target(view, "late result").is_some()
            && if with_prior_run {
                view.run == Some(prior_run)
                    && view.run_descriptors.iter().any(|item| item.run == run)
                    && view.loaded_runs.iter().any(|loaded| {
                        loaded.metadata.run == prior_run
                            && loaded.page_load_state
                                == super::super::TranscriptPageLoadState::Loaded
                    })
                    && view.rows.iter().any(|row| {
                        row.run == prior_run
                            && message_text(row.message()).contains("earlier result")
                    })
                    && view.rows.iter().any(|row| {
                        row.run == run && message_text(row.message()).contains("late result")
                    })
            } else {
                view.rows.iter().any(|row| {
                    row.run == run && message_text(row.message()).contains("late result")
                })
            }
    });
    assert!(
        matches!(
            futures_util::future::select(Box::pin(visible), Box::pin(timeout)).await,
            futures_util::future::Either::Left(_)
        ),
        "the selected page and new durable descriptor must load after the held snapshot"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The real transcript, blocked reads and rapid switches form one cancellation journey."
)]
async fn rapid_seat_switch_keeps_the_final_transcript(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let (executor, host) =
        send_host_history(root.path(), &[(run, "Hull's conversation")], "Acknowledged");
    executor
        .block_on(host.runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(host);
    drop(executor);
    let (executor, data) = open_fragmented_history_project(root.path());
    let runtime = &data.runtime;
    let project = data.project();
    let seat_id = SeatId::new();
    let seat = executor.block_on(async {
        runtime
            .create_seat(project, seat_id, "Builder".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .into_iter()
            .next()
            .unwrap()
    });
    let host = data.host_data();
    let hull = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let builder = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let initial = host.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(initial, hull, "Hull".into(), None, window, cx)
    });
    let blocked_reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_target(host.clone(), builder, "Builder".into(), Some(&seat), cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_target(host, hull, "Hull".into(), None, cx);
        });
    });
    drop(blocked_reads);
    window
        .condition(&view, |view, _| view.rows.iter().any(|row| row.run == run))
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.target, hull);
        assert!(view.rows.iter().all(|row| row.run == run));
        assert_eq!(message_text(view.rows[0].message()), "Hull's conversation");
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "the loopback failure must be saved and reopened"
)]
async fn failed_host_turn_is_visible_after_scratch_host_reopens(
    test_cx: &mut gpui::TestAppContext,
) {
    use std::io::{Read, Write};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let routes = serde_json::json!({"default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "api_key_env":"PATH", "model":"fixture"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut buffer = [0; 4096];
        assert_ne!(socket.read(&mut buffer).unwrap(), 0);
        let body = "{}";
        write!(socket, "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let run = RunId::new();
    let result = data
        .send_seat_message(target, None, "durable prompt".to_owned(), run, None)
        .await
        .unwrap();
    let crate::runtime_data::SeatMessageResult::Started(started) = result else {
        panic!("run was not admitted");
    };
    assert!(matches!(started.completion.await, Ok(Err(_))));
    server.join().unwrap();
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    drop(host);
    let mut reopened =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = reopened.data();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| view.rows.iter().any(|row| row.run == run))
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label == "Response failed.")),
            "persisted failed state remains visible after reopen"
        );
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut reopened);
}

#[gpui::test]
fn terminal_history_displays_failed_interrupted_and_stopped_runs(
    test_cx: &mut gpui::TestAppContext,
) {
    use hull_core::RunState;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (_executor, host) = open_seeded_host_history(root.path());
    let ids: [RunId; 3] = std::array::from_fn(|_| RunId::new());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let runs = [
                (ids[2], "partial reply", RunState::Cancelled),
                (ids[1], "middle message", RunState::Interrupted),
                (ids[0], "older message", RunState::Failed),
            ];
            for (index, (run, text, state)) in runs.into_iter().enumerate() {
                view.insert_loaded_run(
                    hull_runtime::SeatTranscriptRun {
                        run,
                        state: Some(state),
                        task: None,
                        user_messages: Vec::new(),
                    },
                    index,
                    cx,
                );
                view.accept_content_page(
                    run,
                    None,
                    hull_core::TranscriptPage {
                        project: None,
                        run,
                        high_water_sequence: Some(1),
                        blocks: vec![TranscriptMessageBlock {
                            sequence: 1,
                            message: Message::new(
                                MessageId::new(),
                                Role::Assistant,
                                vec![ContentBlock::Text { text: text.into() }],
                            ),
                            committed_at: None,
                        }],
                        fragment: None,
                        next_cursor: None,
                    },
                    cx,
                )
                .unwrap();
            }
        })
    });
    window.update(|window, cx| {
        let actual: Vec<_> = view.read(cx).rows.iter().map(|row| row.run).collect();
        assert_eq!(actual, ids, "older messages precede newer messages");
        let messages: Vec<_> = view
            .read(cx)
            .rows
            .iter()
            .map(|row| message_text(row.message()))
            .collect();
        assert_eq!(
            messages,
            ["older message", "middle message", "partial reply"]
        );
        window.draw(cx).clear(cx);
        let failures = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter(|item| {
                item.label()
                    .is_some_and(|label| label == "Response failed.")
            })
            .count();
        assert_eq!(failures, 1, "only the failed run is marked failed");
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Stopped")),
            "the cancelled run’s partial reply is marked stopped"
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label == "Response interrupted.")),
            "interrupted runs remain visible"
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "real persisted runs and scroll dispatch are one scenario"
)]
async fn scrolling_up_loads_older_runs_after_reopening(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let ids: [RunId; 3] = std::array::from_fn(|_| RunId::new());
    let recent = "newer line\n".repeat(200);
    let (executor, host) = send_host_history(
        root.path(),
        &[(ids[0], "older 0"), (ids[1], "older 1"), (ids[2], &recent)],
        "Acknowledged",
    );
    executor
        .block_on(host.runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(host);
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(project, "Test".into(), root.path().to_owned()))
        .unwrap();
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test");
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(data.host_data(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.rows.iter().any(|row| row.run == ids[2])
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).loaded_runs.len(),
            1,
            "overflow must not load all history"
        )
    });
    for expected in [2, 3] {
        let position = window.update(|window, _| window.bounds().center());
        let event = gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 10_000.0)),
            ..Default::default()
        };
        window.update(|window, cx| {
            window.dispatch_event(gpui::InputEvent::to_platform_input(event), cx);
        });
        window
            .condition(&view, |view, _| {
                view.loaded_runs.len() >= expected && view.rows.len() >= 2 * expected
            })
            .await;
        window.update(|window, cx| {
            assert_eq!(view.read(cx).loaded_runs.len(), expected);
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        });
    }
    window.update(|_, cx| {
        let actual: Vec<_> = view
            .read(cx)
            .rows
            .iter()
            .map(|row| (row.run, row.message().role()))
            .collect();
        let expected: Vec<_> = ids
            .into_iter()
            .flat_map(|run| [(run, Role::User), (run, Role::Assistant)])
            .collect();
        assert_eq!(actual, expected);
    });
}

#[gpui::test]
async fn hull_lead_history_shows_project_free_transcript(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    use hull_runtime::{DeliverSeatMessageInput, RouteId, SeatMessageExecution};
    let run = RunId::new();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = ScriptedProvider::new(vec![text_turn(
        "Host response\n\n```rust\nlet answer = 42;\n```",
    )]);
    let runtime = executor.block_on(async {
        let runtime = crate::runtime_data::test_support::scripted_host_runtime(
            root.path(),
            std::sync::Arc::new(provider),
        )
        .await;
        let handle = runtime
            .send_to_seat_with_cancellation(
                DeliverSeatMessageInput {
                    seat: runtime.hull_seat_id(),
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Show a Rust example".into(),
                        }],
                    ),
                    execution: SeatMessageExecution {
                        run,
                        work: None,
                        route: RouteId::from("host-wake-test"),
                        max_output_tokens: None,
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        handle.completion.await.unwrap().unwrap();
        runtime
            .shutdown(hull_runtime::ShutdownMode::Drain)
            .await
            .unwrap();
        drop(runtime);
        Runtime::open_local(root.path()).await.unwrap()
    });
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(project, "Test".into(), root.path().to_owned()))
        .unwrap();
    let runs = executor
        .block_on(runtime.seat_transcript_runs(None, runtime.hull_seat_id()))
        .unwrap();
    assert!(runs.iter().any(|item| item.run == run));
    let target = SeatViewTarget {
        project: None,
        seat: runtime.hull_seat_id(),
    };
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test");
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(data.host_data(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            !view.rows.is_empty() || view.error.is_some()
        })
        .await;
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.error.is_none(), "history load failed: {:?}", view.error);
        assert!(view.rows.iter().any(|row| matches!(&row.kind, TranscriptRowKind::Block(block)
            if block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text.starts_with("Host response"))))));
        window.draw(cx).clear(cx);
        assert!(gpui_kit::base::test_support::snapshots(window).iter().any(|item| {
            item.label().is_some_and(|label| label.starts_with("Copy message ") && label.ends_with(" from Hull"))
        }), "saved Hull response must identify Hull as its sender");
        assert!(gpui_kit::base::test_support::snapshots(window).iter().any(|item| {
            item.label() == Some("Copy code block 1 from Hull")
        }), "code copy must identify Hull as its sender");
        assert!(gpui_kit::base::test_support::snapshots(window).iter().any(|item| {
            item.label() == Some("Code block 1 from Hull")
        }), "code region must identify Hull as its sender");
        assert!(gpui_kit::base::test_support::snapshots(window).iter().any(|item| {
            item.label() == Some("rust")
        }), "code block header must show its language");
    });
}

fn open_fragmented_history_project(
    root: &std::path::Path,
) -> (tokio::runtime::Runtime, RuntimeProjectData) {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let project = ProjectId::new();
    let runtime = executor.block_on(async {
        let runtime = Runtime::open_local(root).await.unwrap();
        runtime
            .create_project(project, "Test project".into(), root.to_path_buf())
            .await
            .unwrap();
        runtime
    });
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test project");
    (executor, data)
}

fn oversized_mixed_message() -> Message {
    let payload = "🧪\"\\\n".repeat(200_000);
    let call = ToolCall::new(
        ToolCallId::new(),
        "search",
        serde_json::json!({"query": payload, "escaped": "\\\""}),
    )
    .unwrap();
    Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![
            ContentBlock::Text {
                text: "visible Unicode text: café 🥐\nsecond line".into(),
            },
            ContentBlock::Text {
                text: "mixed trailing block".into(),
            },
            ContentBlock::ToolCall(call),
        ],
    )
}

fn mount_fragment_history(
    test_cx: &mut gpui::TestAppContext,
    run: RunId,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    gpui::Entity<TranscriptView>,
    &mut gpui::VisualTestContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (executor, host) = open_seeded_host_history(root.path());
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let target = SeatViewTarget {
            project: Some(ProjectId::new()),
            seat: SeatId::HULL_LEAD,
        };
        let mut view = TranscriptView::new(host, target, "Hull".into(), None, window, cx);
        view.target.project = None;
        view.error = None;
        view.insert_loaded_run(
            hull_runtime::SeatTranscriptRun {
                run,
                state: None,
                task: None,
                user_messages: vec![],
            },
            0,
            cx,
        );
        view
    });
    (root, executor, view, window)
}

fn mixed_message_fragments(
    run: RunId,
    message: &Message,
    corrupt: bool,
) -> (
    hull_core::TranscriptPage,
    TranscriptCursor,
    hull_core::TranscriptPage,
) {
    let mut json = serde_json::to_string(message).unwrap();
    assert!(json.len() > 1_048_576);
    if corrupt {
        assert_eq!(json.pop(), Some('}'));
        json.push('x');
    }
    let split = json.floor_char_boundary(json.len() / 2);
    let total_bytes = json.len() as u64;
    let cursor = TranscriptCursor::new(None, run, Some(0), 2).with_fragment(
        hull_core::TranscriptFragmentCursor {
            sequence: 1,
            message: message.id(),
            offset: split as u64,
            total_bytes,
        },
    );
    let page = |offset, json, final_fragment, next_cursor| hull_core::TranscriptPage {
        project: None,
        run,
        high_water_sequence: Some(2),
        blocks: vec![],
        fragment: Some(hull_core::TranscriptJsonFragment {
            sequence: 1,
            message: message.id(),
            offset,
            total_bytes,
            json,
            final_fragment,
            committed_at: None,
        }),
        next_cursor,
    };
    (
        page(0, json[..split].into(), false, Some(cursor)),
        cursor,
        page(
            split as u64,
            json[split..].into(),
            true,
            Some(TranscriptCursor::new(None, run, Some(1), 2)),
        ),
    )
}

async fn wait_for_first_fragment_page(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
) {
    window
        .condition(view, |view, _| {
            view.fragment_progress().is_some() || view.error.is_some()
        })
        .await;
}

fn click_next_fragment_button(window: &mut gpui::VisualTestContext) {
    window.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = window
        .debug_bounds("transcript-load-next-fragment")
        .expect("a pending fragment exposes a load-next-chunk button");
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
}

async fn load_fragmented_message_to_completion(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    run: RunId,
    message: MessageId,
) {
    for _ in 0..32 {
        let (visible, offset) = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.rows
                    .iter()
                    .any(|row| row.run == run && row.message().id() == message),
                view.current_cursor()
                    .and_then(|cursor| cursor.fragment().map(|fragment| fragment.offset)),
            )
        });
        if visible {
            return;
        }
        assert!(offset.is_some(), "fragment continuation cursor is visible");
        click_next_fragment_button(window);
        window
            .condition(view, |view, _| {
                view.error.is_some()
                    || view
                        .rows
                        .iter()
                        .any(|row| row.run == run && row.message().id() == message)
                    || view
                        .current_cursor()
                        .and_then(|cursor| cursor.fragment().map(|fragment| fragment.offset))
                        != offset
            })
            .await;
        window.update(|_, cx| {
            let view = view.read(cx);
            assert!(
                view.error.is_none(),
                "fragment load failed: {:?}",
                view.error
            );
        });
    }
    let state = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.current_cursor(),
            view.fragment_progress(),
            view.current_page_state(),
            view.error,
        )
    });
    panic!("oversized message did not complete after bounded fragment clicks: {state:?}");
}

fn assert_one_transcript_message(
    view: &TranscriptView,
    run: RunId,
    message: MessageId,
    expected: &Message,
) {
    let rows: Vec<_> = view
        .rows
        .iter()
        .filter(|row| row.run == run && row.message().id() == message)
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message(), expected);
}

fn assert_transcript_order(view: &TranscriptView, run: RunId, ids: [MessageId; 3]) {
    let positions: Vec<_> = view
        .rows
        .iter()
        .filter(|row| row.run == run)
        .map(|row| row.message().id())
        .collect();
    let before = positions
        .iter()
        .position(|id| *id == ids[0])
        .expect("preceding message remains visible");
    let large = positions
        .iter()
        .position(|id| *id == ids[1])
        .expect("complete oversized message is visible");
    let after = positions
        .iter()
        .position(|id| *id == ids[2])
        .expect("following message remains visible");
    assert!(before < large && large < after);
}

#[gpui::test]
fn oversized_mixed_message_is_validated_before_one_row_is_inserted(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let run = RunId::new();
    let large = oversized_mixed_message();
    let (first, continuation, last) = mixed_message_fragments(run, &large, false);
    let (_root, _executor, view, window) = mount_fragment_history(test_cx, run);
    let before = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "before oversized message".into(),
        }],
    );
    let after = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "after oversized message".into(),
        }],
    );
    let before_cursor = TranscriptCursor::new(None, run, Some(0), 2);
    let after_cursor = last.next_cursor;
    let page = |message, sequence, next_cursor| hull_core::TranscriptPage {
        project: None,
        run,
        high_water_sequence: Some(2),
        blocks: vec![TranscriptMessageBlock {
            sequence,
            message,
            committed_at: None,
        }],
        fragment: None,
        next_cursor,
    };
    let ids = [before.id(), large.id(), after.id()];
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.accept_content_page(run, None, page(before, 0, Some(before_cursor)), cx)
                .unwrap();
            view.accept_content_page(run, Some(before_cursor), first, cx)
                .unwrap();
            assert_eq!(view.loaded_runs[0].next_cursor, Some(before_cursor));
            assert_eq!(view.current_cursor(), Some(continuation));
            assert!(view.fragment_progress().is_some());
            assert!(!view.rows.iter().any(|row| row.message().id() == large.id()));
            assert!(
                view.page_label()
                    .is_some_and(|label| label.contains("memory proportional"))
            );
            view.accept_content_page(run, Some(continuation), last, cx)
                .unwrap();
            assert_one_transcript_message(view, run, large.id(), &large);
            view.accept_content_page(run, after_cursor, page(after, 2, None), cx)
                .unwrap();
            assert_transcript_order(view, run, ids);
        })
    });
}

#[gpui::test]
async fn initial_oversized_message_requires_visible_fragment_continuation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let prompt = "Unicode transcript: café 🥐\n".repeat(40_000);
    let (executor, host) = send_host_history(root.path(), &[(run, &prompt)], "Acknowledged");
    let head = executor
        .block_on(host.runtime.transcript_page(None, run, None, 50, 1_048_576))
        .unwrap();
    let message = head
        .fragment
        .expect("first record requires continuation")
        .message;
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    struct Harness {
        transcript: gpui::Entity<TranscriptView>,
        after: gpui::FocusHandle,
    }
    impl gpui::Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::prelude::*;
            gpui::div()
                .size_full()
                .flex()
                .flex_col()
                .on_key_down(|event, window, cx| {
                    if event.keystroke.key == "tab" {
                        window.focus_next(cx);
                        window.prevent_default();
                    }
                })
                .child(self.transcript.clone())
                .child(
                    gpui::div()
                        .id("after-transcript")
                        .track_focus(&self.after)
                        .tab_stop(true)
                        .child("After transcript"),
                )
        }
    }
    use gpui::AppContext as _;
    let (harness, window) = test_cx.add_window_view(move |window, cx| Harness {
        transcript: cx.new(|cx| TranscriptView::new(host, target, "Hull".into(), None, window, cx)),
        after: cx.focus_handle().tab_stop(true),
    });
    let (view, after) = window.update(|_, cx| {
        let harness = harness.read(cx);
        (harness.transcript.clone(), harness.after.clone())
    });
    wait_for_first_fragment_page(window, &view).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.error.is_none(),
            "initial fragment failed: {:?}",
            view.error
        );
        assert!(view.rows.iter().all(|row| row.message().id() != message));
        assert!(
            view.current_cursor()
                .and_then(|cursor| cursor.fragment())
                .is_some()
        );
        assert!(view.page_label().is_some_and(|label| {
            label.contains("memory proportional") && label.contains("bytes")
        }));
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.focus_next(cx);
        // Dispatch both keys before yielding to the page worker.
        for key in ["enter", "tab"] {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            window.dispatch_event(
                gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
            assert_eq!(
                view.read(cx).current_page_state(),
                TranscriptPageLoadState::LoadingNextPage
            );
            window.draw(cx).clear(cx);
            if key == "enter" {
                assert!(view.read(cx).toolbar_focus.is_focused(window));
            }
        }
        assert!(
            after.is_focused(window),
            "Tab must reach the next control while loading"
        );
    });
    window
        .condition(&view, |view, _| !view.current_page_state().is_loading())
        .await;
    load_fragmented_message_to_completion(window, &view, run, message).await;
    window.update(|window, cx| {
        assert!(
            after.is_focused(window),
            "page completion leaves newer focus alone"
        );
        let view = view.read(cx);
        let mut visible = view
            .rows
            .iter()
            .filter(|row| row.run == run && row.message().id() == message);
        let row = visible.next().expect("assembled prompt is visible");
        assert_eq!(row.message().role(), Role::User);
        assert_eq!(message_text(row.message()), prompt);
        assert!(visible.next().is_none());
    });
}

#[gpui::test]
fn malformed_oversized_message_stays_hidden_and_keeps_its_cursor(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let run = RunId::new();
    let large = oversized_mixed_message();
    let (first, cursor, last) = mixed_message_fragments(run, &large, true);
    let (_root, _executor, view, window) = mount_fragment_history(test_cx, run);
    window.update(|_, cx| view.update(cx, |view, cx| {
        view.accept_content_page(run, Some(TranscriptCursor::new(None, run, Some(0), 2)), first, cx).unwrap();
        for page in [last.clone(), last] {
            let error = view.accept_content_page(run, Some(cursor), page, cx).unwrap_err();
            assert_eq!(error, "This transcript message is incomplete or invalid and remains hidden. Retry to reload it.");
            assert_eq!(view.current_cursor(), Some(cursor));
            assert_eq!(view.fragment_progress().map(|(offset, _)| offset), cursor.fragment().map(|fragment| fragment.offset));
            assert!(view.rows.iter().all(|row| row.message().id() != large.id()));
        }
    }));
}

#[gpui::test]
async fn cancelling_fragment_page_on_seat_switch_never_publishes_partial_message(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let prompt = "Unicode transcript: café 🥐\n".repeat(40_000);
    let (executor, host) = send_host_history(root.path(), &[(run, &prompt)], "Acknowledged");
    let first = executor
        .block_on(host.runtime.transcript_page(None, run, None, 50, 1_048_576))
        .unwrap();
    let message = first.fragment.expect("oversized prompt").message;
    let data = host.clone();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    wait_for_first_fragment_page(window, &view).await;
    let alternate = SeatViewTarget {
        project: Some(ProjectId::new()),
        seat: SeatId::new(),
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_next_page(cx);
            assert_eq!(
                view.current_page_state(),
                TranscriptPageLoadState::LoadingNextPage
            );
            view.set_target(data, alternate, "Other seat".into(), None, cx);
            assert!(view.rows.is_empty());
        })
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.target, alternate);
        assert!(view.rows.iter().all(|row| row.message().id() != message));
        assert!(view.fragment_progress().is_none());
    });
}
