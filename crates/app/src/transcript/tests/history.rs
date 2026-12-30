use super::super::TranscriptPageLoadState;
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
async fn initial_history_restores_usage_without_a_tokio_context_on_the_ui_thread(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: host.hull_seat_id(),
    };
    let (view, window) = mount_host_history(test_cx, host, target);
    window
        .condition(&view, |view, _| {
            view.history_load_state == super::super::TranscriptHistoryLoadState::Loaded
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).context_usage(),
            crate::transcript::ContextUsage::Unknown
        )
    });
}

#[gpui::test]
async fn instruction_warnings_display_but_internal_system_messages_stay_hidden(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let system = Message::from_text(Role::System, "Internal system prompt");
    let warning = Message::from_text(
        Role::System,
        "Hull instruction warning: instruction source was truncated",
    )
    .with_diagnostic(hull_core::MessageDiagnostic::InstructionWarning);
    let answer = Message::from_text(Role::Assistant, "Visible answer");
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
            let mut loaded = super::super::LoadedTranscriptRun::new(
                hull_runtime::SeatTranscriptRun {
                    run,
                    state: None,
                    error: None,
                    task: None,
                    user_messages: vec![],
                    started_at: hull_core::Timestamp::now(),
                    fresh_start: None,
                    shell_completion_source: None,
                },
                0,
            );
            loaded.page_load_state = TranscriptPageLoadState::LoadingFirstPage;
            view.loaded_runs.push(loaded);
            view.accept_content_page(
                run,
                None,
                hull_core::TranscriptPage {
                    project: None,
                    run,
                    high_water_sequence: Some(3),
                    blocks: vec![
                        TranscriptMessageBlock {
                            sequence: 1,
                            message: system.clone(),
                            committed_at: None,
                        },
                        TranscriptMessageBlock {
                            sequence: 2,
                            message: warning.clone(),
                            committed_at: None,
                        },
                        TranscriptMessageBlock {
                            sequence: 3,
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
            assert!(view.rows.iter().any(|row| {
                row.message()
                    .is_some_and(|message| message.id() == answer.id())
            }));
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("Internal system prompt"))
        }));
        // The warning's row renders; its copy control names the System sender.
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("from System"))
        }));
        assert!(!view.read(cx).rows.iter().any(|row| {
            row.message()
                .is_some_and(|message| message.id() == system.id())
        }));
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

/// A run that grew since its pages were read still takes its first page back as the page above
/// the ones in memory, though that page's cursor now carries a later high-water mark.
#[gpui::test]
async fn a_grown_run_takes_its_first_page_back_above(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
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
            let mut loaded = super::super::LoadedTranscriptRun::new(
                hull_runtime::SeatTranscriptRun {
                    run,
                    state: None,
                    error: None,
                    task: None,
                    user_messages: vec![],
                    started_at: hull_core::Timestamp::now(),
                    fresh_start: None,
                    shell_completion_source: None,
                },
                0,
            );
            loaded.pages = vec![None, Some(TranscriptCursor::new(None, run, Some(1), 2))];
            loaded.resident = 1..2;
            loaded.page_load_state = TranscriptPageLoadState::LoadingNextPage;
            view.loaded_runs.push(loaded);
            view.accept_content_page(
                run,
                None,
                hull_core::TranscriptPage {
                    project: None,
                    run,
                    high_water_sequence: Some(3),
                    blocks: vec![TranscriptMessageBlock {
                        sequence: 1,
                        message: Message::from_text(Role::Assistant, "first"),
                        committed_at: None,
                    }],
                    fragment: None,
                    next_cursor: Some(TranscriptCursor::new(None, run, Some(1), 3)),
                },
                cx,
            )
            .unwrap();
            let loaded = &view.loaded_runs[0];
            assert_eq!((loaded.pages.len(), loaded.resident.clone()), (2, 0..2));
        });
    });
}

/// A page of only hidden messages adds no rows, yet still leaves memory when the chat is over
/// its row budget.
#[gpui::test]
async fn a_page_of_hidden_messages_still_leaves_memory(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let run = RunId::new();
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
            view.insert_loaded_run(
                hull_runtime::SeatTranscriptRun {
                    run,
                    state: Some(hull_core::RunState::Failed),
                    error: None,
                    task: None,
                    user_messages: vec![],
                    started_at: hull_core::Timestamp::now(),
                    fresh_start: None,
                    shell_completion_source: Some(RunId::new()),
                },
                0,
                cx,
            );
            let loaded = &mut view.loaded_runs[0];
            let second = TranscriptCursor::new(None, run, Some(1), 200);
            loaded.pages = vec![None, Some(second)];
            loaded.resident = 1..2;
            loaded.page_load_state = TranscriptPageLoadState::LoadingNextPage;
            let page = |blocks: Vec<(u64, Message)>, next_cursor| hull_core::TranscriptPage {
                project: None,
                run,
                high_water_sequence: Some(200),
                blocks: blocks
                    .into_iter()
                    .map(|(sequence, message)| TranscriptMessageBlock {
                        sequence,
                        message,
                        committed_at: None,
                    })
                    .collect(),
                fragment: None,
                next_cursor,
            };
            // The chat follows its newest message, far from the hidden page at the start.
            // The same words pasted by the user later must remain visible.
            let hidden = Message::from_text(Role::User, "Background command finished.");
            view.accept_content_page(run, None, page(vec![(1, hidden)], Some(second)), cx)
                .unwrap();
            view.loaded_runs[0].page_load_state = TranscriptPageLoadState::LoadingNextPage;
            let shown = (2..=121)
                .map(|sequence| {
                    let role = if sequence % 2 == 0 {
                        Role::Assistant
                    } else {
                        Role::User
                    };
                    (
                        sequence,
                        Message::from_text(role, "Background command finished."),
                    )
                })
                .collect();
            view.accept_content_page(run, Some(second), page(shown, None), cx)
                .unwrap();
            assert_eq!(
                (view.rows.len(), view.loaded_runs[0].resident.clone()),
                (121, 0..2)
            );
            view.drop_far_pages(0, cx);
            assert_eq!(view.loaded_runs[0].resident, 1..2);
            assert_eq!(
                view.rows
                    .iter()
                    .filter(|row| matches!(row.kind, TranscriptRowKind::TerminalNotice))
                    .count(),
                1
            );
        });
    });
}

/// Finished tool calls fold into one line, so the top visible row of a chat that follows its
/// latest message can be hundreds of rows above it.
#[gpui::test]
async fn a_long_folded_run_settles_at_its_latest_message(test_cx: &mut gpui::TestAppContext) {
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    // Three long runs, as a busy seat has; each durable event below reloads the latest page.
    let mut turns = Vec::new();
    for _ in 0..3 {
        turns.extend((0..12).flat_map(|_| paged_history_turns().into_iter().take(1)));
        turns.push(text_turn("end of reply"));
    }
    let (_executor, host) = send_host_history_with_provider(
        root.path(),
        &[
            (RunId::new(), "Read everything"),
            (RunId::new(), "Read it again"),
            (RunId::new(), "And again"),
        ],
        ScriptedProvider::new(turns),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = mount_host_history(test_cx, host, target);
    window
        .condition(&view, |view, _| !view.rows.is_empty())
        .await;
    for _ in 0..8 {
        view.update(window, |view, cx| view.refresh_from_durable_event(cx));
        window
            .condition(&view, |view, _| {
                view.rows.len() > 100
                    && view.follow_tail_run.is_none()
                    && view.load_tasks.is_empty()
                    && !view
                        .loaded_runs
                        .iter()
                        .any(|loaded| loaded.page_load_state.is_loading())
            })
            .await;
    }
    view.read_with(window, |view, _| {
        let keys: std::collections::HashSet<_> = view.rows.iter().map(TranscriptRow::key).collect();
        assert_eq!(keys.len(), view.rows.len(), "no row is held twice");
        for loaded in &view.loaded_runs {
            let starts: std::collections::HashSet<_> = loaded
                .pages
                .iter()
                .map(|page| page.and_then(TranscriptCursor::after_sequence))
                .collect();
            assert_eq!(starts.len(), loaded.pages.len(), "no page is listed twice");
        }
        assert!(
            view.rows.len() <= super::super::history::MAX_LOADED_ROWS,
            "{} rows: {:?}",
            view.rows.len(),
            view.loaded_runs
                .iter()
                .map(|loaded| (
                    loaded.descriptor_index,
                    loaded.resident.clone(),
                    loaded.pages.len()
                ))
                .collect::<Vec<_>>()
        );
        assert!(
            view.rows.last().is_some_and(|row| matches!(
                row.message().unwrap().content(),
                [hull_core::ContentBlock::Text { text }] if text == "end of reply"
            )),
            "the latest message stays loaded"
        );
    });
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
    use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution};
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async {
        let runtime = crate::runtime_data::test_support::scripted_host_runtime(
            root,
            std::sync::Arc::new(provider),
        )
        .await;
        for &(run, prompt) in turns {
            let handle = runtime
                .send_to_seat(DeliverSeatMessageInput {
                    steer_busy: false,
                    seat: runtime.hull_seat_id(),
                    message: Message::from_text(Role::User, prompt),
                    execution: SeatMessageExecution {
                        run,
                        work: None,
                        max_output_tokens: None,
                    },
                })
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
        assert!(view.read(cx).rows.iter().any(|row| {
            row.run == run
                && row
                    .message()
                    .is_some_and(|message| message.role() == Role::User)
        }));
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
                .filter(|row| row.run == run
                    && row
                        .message()
                        .is_some_and(|message| message.role() == Role::User))
                .count(),
            1
        );
    });
}

#[gpui::test]
async fn durable_events_reload_transcript_across_held_descriptor_read_states(
    test_cx: &mut gpui::TestAppContext,
) {
    for case in [
        DescriptorCase::Empty,
        DescriptorCase::Existing,
        DescriptorCase::Completion,
    ] {
        held_descriptor_read_reloads_new_run(test_cx, case).await;
    }
}

#[derive(Clone, Copy)]
enum DescriptorCase {
    Empty,
    Existing,
    Completion,
}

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
                        max_output_tokens: Some(32),
                    },
                    RouteId::from("local"),
                    vec![Message::from_text(Role::User, "Earlier task")],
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
                    row.run == prior_run
                        && row
                            .message()
                            .is_some_and(|message| message_text(message).contains("earlier result"))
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
                            && row.message().is_some_and(|message| {
                                message_text(message).contains("earlier result")
                            })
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
                max_output_tokens: Some(32),
            },
            RouteId::from("local"),
            vec![Message::from_text(Role::User, "New task")],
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
                            && row.message().is_some_and(|message| {
                                message_text(message).contains("earlier result")
                            })
                    })
                    && view.rows.iter().any(|row| {
                        row.run == run
                            && row.message().is_some_and(|message| {
                                message_text(message).contains("late result")
                            })
                    })
            } else {
                view.rows.iter().any(|row| {
                    row.run == run
                        && row
                            .message()
                            .is_some_and(|message| message_text(message).contains("late result"))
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
            view.set_target(host.clone(), hull, "Hull".into(), None, cx);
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
        assert_eq!(
            message_text(view.rows[0].message().unwrap()),
            "Hull's conversation"
        );
    });
    // A finished turn hands the same chat back with no current run: it stays where it was read.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.list.scroll_to(gpui::ListOffset::default());
            view.expanded_message_details.insert(view.rows[0].key());
            view.set_target(host.clone(), hull, "Hull".into(), None, cx);
            assert!(!view.list.is_following_tail());
            assert!(view.expanded_message_details.contains(&view.rows[0].key()));
        });
    });
    // A clear from outside this view, such as `hull seat send /clear`, still empties it.
    executor
        .block_on(host.runtime.clear_transcript_context(None, hull.seat))
        .unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_from_durable_event(cx)));
    window
        .condition(&view, |view, _| view.rows.is_empty())
        .await;
}

#[gpui::test]
async fn failed_host_turn_is_visible_after_scratch_host_reopens(
    test_cx: &mut gpui::TestAppContext,
) {
    use std::io::Write;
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
        crate::runtime_data::test_support::read_provider_request(&mut socket);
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
        .send_seat_message(
            target,
            None,
            "durable prompt".to_owned(),
            run,
            Vec::new(),
            false,
        )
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
        .condition(&view, |view, _| {
            view.loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == run && !loaded.pages.is_empty())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| label
                    .starts_with("Response failed.")
                    && label.contains("sign-in"))),
            "persisted failed state remains visible after reopen: {:?}",
            snapshots
                .iter()
                .filter_map(|s| s.label())
                .collect::<Vec<_>>()
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Continue")),
            "continuing cannot get past a rejected sign-in"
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
    let ids: [RunId; 7] = std::array::from_fn(|_| RunId::new());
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
                (ids[2], "partial reply", RunState::Interrupted),
                (ids[1], "middle message", RunState::Cancelled),
                (ids[0], "older message", RunState::Failed),
            ];
            for (index, (run, text, state)) in runs.into_iter().enumerate() {
                view.insert_loaded_run(
                    hull_runtime::SeatTranscriptRun {
                        run,
                        state: Some(state),
                        error: (state == RunState::Failed).then_some(
                            "The provider returned malformed response data. Try again.".into(),
                        ),
                        task: None,
                        user_messages: Vec::new(),
                        started_at: hull_core::Timestamp::now(),
                        fresh_start: None,
                        shell_completion_source: None,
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
                            message: Message::from_text(Role::Assistant, text),
                            committed_at: None,
                        }],
                        fragment: None,
                        next_cursor: None,
                    },
                    cx,
                )
                .unwrap();
            }
            let ended =
                "The provider connection ended before it sent output. Try again in a moment.";
            view.insert_loaded_run(
                hull_runtime::SeatTranscriptRun {
                    run: ids[3],
                    state: Some(RunState::Failed),
                    error: Some(ended.into()),
                    task: None,
                    user_messages: Vec::new(),
                    started_at: hull_core::Timestamp::now(),
                    fresh_start: None,
                    shell_completion_source: None,
                },
                3,
                cx,
            );
            let ended_runs = [
                (4, RunState::Cancelled),
                (5, RunState::Interrupted),
                (6, RunState::Failed),
            ];
            for (index, state) in ended_runs {
                let run = ids[index];
                view.insert_loaded_run(
                    hull_runtime::SeatTranscriptRun {
                        run,
                        state: Some(state),
                        error: None,
                        task: None,
                        user_messages: Vec::new(),
                        started_at: hull_core::Timestamp::now(),
                        fresh_start: None,
                        shell_completion_source: None,
                    },
                    index,
                    cx,
                );
                if index == 6 {
                    let hook = TranscriptMessageBlock {
                        sequence: 1,
                        message: Message::from_text(Role::HookNote, "hook"),
                        committed_at: None,
                    };
                    view.accept_content_page(
                        run,
                        None,
                        hull_core::TranscriptPage {
                            project: None,
                            run,
                            high_water_sequence: Some(1),
                            blocks: vec![hook],
                            fragment: None,
                            next_cursor: None,
                        },
                        cx,
                    )
                    .unwrap();
                }
            }
            // Reloading the same run after it leaves memory keeps one run-owned notice.
            let metadata = view
                .loaded_runs
                .iter()
                .find(|loaded| loaded.metadata.run == ids[3])
                .unwrap()
                .metadata
                .clone();
            view.remove_run(ids[3]);
            view.insert_loaded_run(metadata, 3, cx);
        })
    });
    window.update(|window, cx| {
        let actual: Vec<_> = view.read(cx).rows.iter().map(|row| row.run).collect();
        for run in ids {
            assert_eq!(view.read(cx).rows.iter().filter(|row| row.run == run && matches!(row.kind, TranscriptRowKind::TerminalNotice)).count(), 1);
            assert!(actual.contains(&run));
        }
        let messages: Vec<_> = view
            .read(cx)
            .rows
            .iter()
            .filter_map(|row| row.message().filter(|message| message.role() == Role::Assistant).map(message_text))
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
                    .is_some_and(|label| label == "Response failed. The provider returned malformed response data. Try again.")
            })
            .count();
        assert_eq!(failures, 1, "the failed run with content is marked failed");
        assert!(
            gpui_kit::base::test_support::snapshots(window).iter().any(|item| item
                .label()
                .is_some_and(|label| label == "Response failed. The provider connection ended before it sent output. Try again in a moment.")),
            "a failed run with no visible message keeps its safe reason"
        );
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
            "old interruptions keep their status"
        );
        assert_eq!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter(|item| item.label() == Some("Interrupted. Send a message to continue."))
                .count(),
            1,
            "only the latest interruption invites a manual follow-up"
        );
    });
    // The latest run failing in a way carrying on can get past offers to.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let mut latest = view
                .loaded_runs
                .iter()
                .find(|loaded| loaded.metadata.run == ids[2])
                .unwrap()
                .metadata
                .clone();
            latest.state = Some(RunState::Failed);
            latest.error = Some(hull_runtime::ProviderError::Transient.response_reason());
            view.remove_run(ids[2]);
            view.insert_loaded_run(latest, 0, cx);
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Continue"))
        );
    });
}

#[gpui::test]
async fn terminal_notice_survives_runtime_restart(test_cx: &mut gpui::TestAppContext) {
    use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution, testing::ScriptedProvider};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let run = RunId::new();
    executor.block_on(async {
        let provider =
            ScriptedProvider::new(vec![vec![Err(hull_runtime::ProviderError::InvalidRequest)]]);
        let runtime = crate::runtime_data::test_support::scripted_host_runtime(
            root.path(),
            std::sync::Arc::new(provider),
        )
        .await;
        let handle = runtime
            .send_to_seat(DeliverSeatMessageInput {
                steer_busy: false,
                seat: runtime.hull_seat_id(),
                message: Message::from_text(Role::User, "Fail this run"),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    max_output_tokens: None,
                },
            })
            .await
            .unwrap();
        assert!(handle.completion.await.unwrap().is_err());
        assert_eq!(
            runtime.run_record(None, run).await.unwrap().unwrap().state,
            hull_core::RunState::Failed
        );
    });
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime,
        executor.handle().clone(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = mount_host_history(test_cx, host, target);
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == run && matches!(row.kind, TranscriptRowKind::TerminalNotice))
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .rows
                .iter()
                .filter(
                    |row| row.run == run && matches!(row.kind, TranscriptRowKind::TerminalNotice)
                )
                .count(),
            1
        );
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
                error: None,
                task: None,
                user_messages: vec![],
                started_at: hull_core::Timestamp::now(),
                fresh_start: None,
                shell_completion_source: None,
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

fn assert_one_transcript_message(
    view: &TranscriptView,
    run: RunId,
    message: MessageId,
    expected: &Message,
) {
    let rows: Vec<_> = view
        .rows
        .iter()
        .filter(|row| row.run == run && row.message().is_some_and(|value| value.id() == message))
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message(), Some(expected));
}

fn assert_transcript_order(view: &TranscriptView, run: RunId, ids: [MessageId; 3]) {
    let positions: Vec<_> = view
        .rows
        .iter()
        .filter(|row| row.run == run)
        .filter_map(|row| row.message().map(Message::id))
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
    let before = Message::from_text(Role::User, "before oversized message");
    let after = Message::from_text(Role::Assistant, "after oversized message");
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
            assert_eq!(view.loaded_runs[0].next_page(), Some(continuation));
            assert!(view.fragment_progress().is_some());
            assert!(!view.rows.iter().any(|row| {
                row.message()
                    .is_some_and(|message| message.id() == large.id())
            }));
            assert_eq!(view.page_label(), Some("Loading message 50%".to_owned()));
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
            assert_eq!(view.loaded_runs[0].next_page(), Some(cursor));
            assert_eq!(view.fragment_progress().map(|(offset, _)| offset), cursor.fragment().map(|fragment| fragment.offset));
            assert!(view.rows.iter().all(|row| row.message().is_none_or(|message| message.id() != large.id())));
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
            // The next part loads as soon as the first arrives.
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
        assert!(
            view.rows
                .iter()
                .all(|row| row.message().is_none_or(|value| value.id() != message))
        );
        assert!(view.fragment_progress().is_none());
    });
}

#[gpui::test]
async fn images_an_agent_looked_at_stay_in_the_activity_row(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let root = tempfile::tempdir().unwrap();
    let (executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: host.hull_seat_id(),
    };
    let image = |width| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(width, 90)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let artifact = executor
            .block_on(
                host.runtime
                    .write_image_attachment(png.into_inner(), "image/png".into()),
            )
            .unwrap();
        ContentBlock::Image { artifact }
    };
    // Two calls make one stretch; a later run's single call is a row of its own.
    let (stretch, lone) = (RunId::new(), RunId::new());
    let mut rows = Vec::new();
    for (run, content) in [
        (stretch, vec![image(100)]),
        (stretch, vec![image(180), image(140)]),
        (lone, vec![image(120)]),
    ] {
        let call = ToolCall::new(ToolCallId::new(), "screenshot", serde_json::json!({})).unwrap();
        let result = ToolResult::new(call.id(), ToolOutcome::Success { content });
        for (role, block) in [
            (Role::Assistant, ContentBlock::ToolCall(call)),
            (Role::Tool, ContentBlock::ToolResult(result)),
        ] {
            rows.push(TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                    sequence: rows.len() as u64 + 1,
                    message: Message::new(MessageId::new(), role, vec![block]),
                    committed_at: None,
                }),
            });
        }
    }
    let group: &'static str = format!("transcript-tool-group-{}", rows[0].key().suffix()).leak();
    let lone_call: &'static str = {
        let Some(ContentBlock::ToolCall(call)) = rows[4]
            .message()
            .and_then(|message| message.content().first())
        else {
            panic!("the lone call")
        };
        format!(
            "transcript-tool-call-{}-{}",
            rows[4].key().suffix(),
            call.id()
        )
        .leak()
    };
    let (view, window) = mount_host_history(test_cx, host, target);
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.edit_rows(|loaded| *loaded = rows);
            view.list.reset(view.rows.len());
            view.sync_message_images(cx);
            cx.notify();
        })
    });
    window
        .condition(&view, |view, _| {
            view.message_images
                .values()
                .filter(|image| matches!(image, super::super::images::Thumbnail::Ready(..)))
                .count()
                == 4
        })
        .await;
    let labelled = |window: &mut gpui::VisualTestContext, label: &str| {
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let mut bounds: Vec<_> = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|item| item.label() == Some(label))
                .map(|item| item.bounds())
                .collect();
            bounds.sort_by(|a, b| {
                (a.top(), a.left())
                    .partial_cmp(&(b.top(), b.left()))
                    .unwrap()
            });
            bounds
        })
    };
    assert!(
        labelled(window, "Open image").is_empty(),
        "closed rows show no images"
    );
    assert_eq!(labelled(window, "Show 2 steps: Read 3 images").len(), 1);
    let toggle = window.debug_bounds(group).expect("one activity row");
    window.simulate_click(toggle.center(), gpui::Modifiers::default());
    // The steps grow open.
    window.run_until_parked();
    window
        .executor()
        .timer(std::time::Duration::from_millis(500))
        .await;
    let thumbnails = labelled(window, "Open image");
    let [first, second, third] = thumbnails.as_slice() else {
        panic!("an open stretch shows its images: {thumbnails:?}")
    };
    for bounds in [first, second, third] {
        assert_eq!(bounds.size, gpui::size(gpui::px(96.), gpui::px(64.)));
    }
    assert_eq!(third.left() - second.right(), gpui::px(8.));
    for (bounds, width) in [(*first, 100.), (*third, 140.)] {
        let opened = crate::test_wait::open_and_close_image(window, bounds).await;
        assert_eq!(opened.size.width, gpui::px(width));
    }
    let toggle = window.debug_bounds(lone_call).expect("the lone call row");
    window.simulate_click(toggle.center(), gpui::Modifiers::default());
    window.run_until_parked();
    window
        .executor()
        .timer(std::time::Duration::from_millis(500))
        .await;
    let thumbnails = labelled(window, "Open image");
    assert_eq!(thumbnails.len(), 4);
    // They line up with the row's title, past its icon.
    let title = toggle.left() + gpui::px(crate::theme::ICON_SIZE + crate::theme::spacing::ICON_GAP);
    assert_eq!(
        thumbnails
            .iter()
            .map(|b| b.left())
            .filter(|left| *left == title)
            .count(),
        1
    );
}

/// Scrolling moves the content by exactly what the wheel asked, in both directions, past a long
/// Markdown reply between activity summaries and teammate messages, idle or while it grows below.
#[gpui::test]
fn scrolling_past_a_long_reply_never_jumps(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_reduce_motion(true));
    let root = tempfile::tempdir().unwrap();
    let section = "## Findings\n\nThe beds face north and need more light than the plan allows for.\n\n\
                   - raise the south fence\n- move the water butt\n- keep the path clear\n\n";
    let mut messages = Vec::new();
    for turn in 0..4 {
        messages.push(Message::from_text(Role::User, format!("Question {turn}")));
        let id = ToolCallId::new();
        let call = ToolCall::new(id, "todo", serde_json::json!({"action":"read"})).unwrap();
        messages.push(Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ));
        messages.push(Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                id,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: "done".into(),
                    }],
                },
            ))],
        ));
        messages.push(Message::from_text(Role::Assistant, section.repeat(40)));
        // A teammate's card, long enough to parse off the main thread too.
        messages.push(
            Message::from_text(Role::User, section.repeat(40)).with_sender_label("Planter".into()),
        );
    }
    let (_executor, view, window) =
        super::tool_cards::mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    let draw = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(window);
    window.run_until_parked();
    draw(window);
    // Where each drawn row sits, keyed by row index.
    let shown = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            let view = view.read(cx);
            (0..view.rows.len())
                .filter_map(|index| Some((index, view.list.bounds_for_item(index)?.top())))
                .collect::<std::collections::BTreeMap<_, _>>()
        })
    };
    let center = gpui::point(gpui::px(450.), gpui::px(300.));
    let step = gpui::px(120.);
    for (direction, turns) in [(1., 70), (-1., 70), (1., 20), (-1., 20)] {
        for turn in 0..turns {
            let before = shown(window);
            let at_end = window.update(|_, cx| {
                let list = &view.read(cx).list;
                let offset = -list.scroll_px_offset_for_scrollbar().y;
                if direction > 0. {
                    offset < step
                } else {
                    list.max_offset_for_scrollbar().y - offset < step
                }
            });
            window.simulate_event(gpui::ScrollEvent {
                position: center,
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), step * direction)),
                ..Default::default()
            });
            // The reply below grows while the reader is elsewhere.
            if turn % 9 == 0 {
                window.update(|_, cx| {
                    view.update(cx, |view, cx| {
                        view.provisional_text.push_str("Still counting the beds. ");
                        view.remeasure_provisional_row();
                        cx.notify();
                    })
                });
            }
            draw(window);
            window.run_until_parked();
            draw(window);
            if at_end {
                continue;
            }
            let after = shown(window);
            for (index, top) in &after {
                if let Some(old) = before.get(index) {
                    let moved = (*top - *old).as_f32();
                    assert!(
                        (moved - step.as_f32() * direction).abs() < 1.,
                        "row {index} moved {moved} on step {turn} towards {direction}"
                    );
                }
            }
        }
    }
}

/// Jumping to an earlier turn glides through the chat as a jump to a later one does, lands on the
/// turn, yields to the wheel and, with Reduce Motion, lands at once. An older-history load says
/// nothing unless it is slow.
#[gpui::test]
fn earlier_turns_glide_like_later_ones(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut messages = Vec::new();
    for turn in 0..6 {
        messages.push(Message::from_text(Role::User, format!("Question {turn}")));
        messages.push(Message::from_text(
            Role::Assistant,
            "The beds face north.\n\n".repeat(30),
        ));
    }
    let (_executor, view, window) =
        super::tool_cards::mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    let draw = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.run_until_parked();
    };
    draw(window);
    let top = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| view.read(cx).list.logical_scroll_top().item_ix)
    };
    // Every row the reader passes on the way, one entry per frame.
    let jump = |window: &mut gpui::VisualTestContext, row: usize| {
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.pause_following_tail();
                let motion = view.scroll_motion.clone();
                motion.reveal_item(view, row, cx);
            })
        });
        let mut seen = Vec::new();
        for _ in 0..60 {
            draw(window);
            window.update(|window, cx| window.simulate_next_frame(cx));
            window.run_until_parked();
            seen.push(top(window));
        }
        seen.dedup();
        seen
    };
    jump(window, 10);
    for (row, forward) in [(2, false), (10, true), (0, false)] {
        let start = top(window);
        let seen = jump(window, row);
        assert!(seen.len() > 3, "{start} to {row} snapped: {seen:?}");
        let lands = window.update(|_, cx| {
            let list = &view.read(cx).list;
            list.bounds_for_item(row)
                .is_some_and(|turn| list.viewport_bounds().contains(&turn.origin))
        });
        assert!(lands, "{start} to {row} did not land on the turn: {seen:?}");
        assert!(
            seen.windows(2).all(|pair| (pair[1] > pair[0]) == forward),
            "{start} to {row} went back and forth: {seen:?}"
        );
    }

    // Older rows arriving before the glide starts do not send it to another message.
    jump(window, 10);
    let (wanted, older) = window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let older = view.rows[0].clone();
            let older = TranscriptRow {
                run: RunId::new(),
                ..older
            };
            let motion = view.scroll_motion.clone();
            motion.reveal_item(view, 2, cx);
            (view.rows[2].key(), older)
        })
    });
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            view.edit_rows(|rows| rows.insert(0, older));
            view.list.splice(0..0, 1);
        })
    });
    for _ in 0..60 {
        draw(window);
        window.update(|window, cx| window.simulate_next_frame(cx));
        window.run_until_parked();
    }
    let landed = window.update(|_, cx| {
        let view = view.read(cx);
        view.rows[view.list.logical_scroll_top().item_ix].key()
    });
    assert_eq!(landed, wanted);
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            view.edit_rows(|rows| rows.remove(0));
            view.list.splice(0..1, 0);
        })
    });

    jump(window, 10);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let motion = view.scroll_motion.clone();
            motion.reveal_item(view, 0, cx);
        })
    });
    for _ in 0..4 {
        draw(window);
        window.update(|window, cx| window.simulate_next_frame(cx));
        window.run_until_parked();
    }
    window.simulate_event(gpui::ScrollEvent {
        position: gpui::point(gpui::px(450.), gpui::px(300.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-40.))),
        ..Default::default()
    });
    draw(window);
    let held = top(window);
    for _ in 0..30 {
        window.update(|window, cx| window.simulate_next_frame(cx));
        draw(window);
    }
    assert_eq!(top(window), held, "the wheel did not interrupt the glide");

    window.update(|_, cx| cx.set_reduce_motion(true));
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let motion = view.scroll_motion.clone();
            motion.reveal_item(view, 2, cx);
        })
    });
    draw(window);
    assert_eq!(top(window), 2);

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.history_lookup_allowed = true;
            view.run_descriptors = vec![hull_runtime::SeatTranscriptRun {
                run: RunId::new(),
                state: None,
                error: None,
                task: None,
                user_messages: vec![],
                started_at: hull_core::Timestamp::now(),
                fresh_start: None,
                shell_completion_source: None,
            }];
            view.next_older_run_index = 0;
            view.request_older_run(cx);
            // Hold the load open, however quickly the store would have answered.
            view.load_tasks.clear();
            assert_eq!(view.page_label(), None);
        })
    });
    window
        .executor()
        .advance_clock(std::time::Duration::from_millis(700));
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).page_label(),
            Some("Loading older transcript".to_owned())
        );
    });
}
