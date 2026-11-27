use super::super::{TranscriptHistoryLoadState, TranscriptPageLoadState};
use super::*;
use crate::{runtime_data::RuntimeProjectData, seat_view::SeatViewTarget};
use hull_core::{ProjectId, RunTarget, SeatId, TranscriptCursor};
use hull_runtime::{NewRun, Runtime, Store};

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
async fn internal_system_messages_stay_stored_but_not_in_chat(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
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
    for message in [&system, &answer] {
        store
            .append_transcript(run, AttemptId::FIRST, message)
            .unwrap();
    }
    store
        .finish_run(run, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    drop(store);
    let (executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.message().id() == answer.id())
        })
        .await;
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
    assert!(
        executor
            .block_on(
                host.runtime
                    .transcript_content_page(None, run, None, 16, 4096)
            )
            .unwrap()
            .blocks
            .iter()
            .any(|entry| entry.message == system)
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Seeds both history sources and checks them in one mounted transcript."
)]
async fn a_committed_task_prompt_is_shown_once(test_cx: &mut gpui::TestAppContext) {
    use hull_core::{CreateWorkInput, Scope, TaskId};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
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
    executor.block_on(async {
        runtime
            .create_project(project, "Test project".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Reviewer".into(), "reviewer".into())
            .await
            .unwrap();
        runtime
            .create_work_with_message(
                CreateWorkInput {
                    task,
                    scope: Scope::of_project(project),
                    title: "Review the plan".into(),
                    outcome: "Review".into(),
                    done_condition: "Review delivered".into(),
                    owner: seat,
                },
                relayed.clone(),
            )
            .await
            .unwrap();
        runtime
            .shutdown(hull_runtime::ShutdownMode::Drain)
            .await
            .unwrap();
    });
    drop(runtime);
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    for message in [&relayed, &distinct] {
        store
            .append_transcript(run, AttemptId::FIRST, message)
            .unwrap();
    }
    store
        .finish_run(run, hull_core::RunState::Completed, seat, None)
        .unwrap();
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    drop(store);
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test project");
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let selected = snapshot
            .seats
            .iter()
            .find(|candidate| candidate.seat == target.seat)
            .unwrap();
        TranscriptView::new(
            data.host_data(),
            target,
            "Reviewer".into(),
            Some(selected),
            window,
            cx,
        )
    });
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.message().id() == distinct.id())
                || view.error.is_some()
        })
        .await;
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

fn append_finished_host_run(store: &Store, run: RunId, text: &str) {
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text: text.into() }],
            ),
        )
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
}

#[gpui::test]
async fn failed_refresh_keeps_sent_host_message_visible(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let run = RunId::new();
    append_finished_host_run(&store, run, "Keep this sent message");
    drop(store);
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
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
    window.update(|_, cx| view.update(cx, |view, cx| view.retry_load(cx)));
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    for text in ["older message", "newer message"] {
        append_finished_host_run(&store, RunId::new(), text);
    }
    drop(store);
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (observed, release) = super::hold_descriptor_read((None, target.seat));
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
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
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry")),
            "failed initial page must retain a visible retry"
        );
        assert_eq!(
            view.read(cx).older_run_load_state,
            super::super::OlderRunLoadState::Idle,
            "do not replace the initial-page error by starting an older page"
        );
    });
}

#[gpui::test]
async fn failing_to_load_an_older_run_keeps_initial_hull_history_resolved(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let older = RunId::new();
    let newer = RunId::new();
    for (run, text) in [(older, "older message"), (newer, "newer message")] {
        append_finished_host_run(&store, run, text);
    }
    drop(store);
    let (executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host.clone(), target, "Hull".into(), None, window, cx)
    });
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
        assert!(
            !view.read(cx).is_hull_history_unresolved(),
            "an older-page error must not revoke the known initial history"
        )
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The real transcript load and interrupted view action form one regression."
)]
async fn starting_run_during_older_page_load_keeps_history_recoverable(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::StartedRun;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let older = RunId::new();
    let newer = RunId::new();
    for (run, text) in [(older, "older message"), (newer, "newer message")] {
        append_finished_host_run(&store, run, text);
    }
    drop(store);
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.history_load_state == TranscriptHistoryLoadState::Loaded
                && view.rows.iter().any(|row| row.run == newer)
        })
        .await;
    let (_provisional_sender, provisional) = tokio::sync::mpsc::channel(4);
    let (_completion_sender, completion) = tokio::sync::oneshot::channel();
    let started = StartedRun {
        project: None,
        task: None,
        owner: SeatId::HULL_LEAD,
        run: RunId::new(),
        attempt: AttemptId::FIRST,
        tool_activity: None,
        provisional: crate::runtime_data::RunProvisionalReceiver::PerRun(provisional),
        completion,
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.request_older_run(cx);
            assert!(view.loaded_runs.iter().any(|run| run.metadata.run == older
                && run.page_load_state == TranscriptPageLoadState::LoadingFirstPage));
            view.attach_started_run(started, None, cx);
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
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == older && message_text(row.message()) == "older message")
        })
        .await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The paged transcript and interrupted view action form one regression."
)]
async fn starting_run_during_next_page_load_preserves_cursor(test_cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::StartedRun;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let old = RunId::new();
    store
        .begin_run(&NewRun {
            id: old,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    for index in 0..60 {
        store
            .append_transcript(
                old,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: format!("page message {index}"),
                    }],
                ),
            )
            .unwrap();
    }
    store
        .finish_run(old, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    drop(store);
    let (_executor, host) = open_seeded_host_history(root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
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
    let (_provisional_sender, provisional) = tokio::sync::mpsc::channel(4);
    let (_completion_sender, completion) = tokio::sync::oneshot::channel();
    let started = StartedRun {
        project: None,
        task: None,
        owner: SeatId::HULL_LEAD,
        run: RunId::new(),
        attempt: AttemptId::FIRST,
        tool_activity: None,
        provisional: crate::runtime_data::RunProvisionalReceiver::PerRun(provisional),
        completion,
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_next_page(cx);
            assert!(view.loaded_runs.iter().any(|run| run.metadata.run == old
                && run.page_load_state == TranscriptPageLoadState::LoadingNextPage));
            view.attach_started_run(started, None, cx);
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
    window.update(|_, cx| view.update(cx, |view, cx| view.load_next_page(cx)));
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == old && message_text(row.message()) == "page message 59")
        })
        .await;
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Hull's conversation".into(),
                }],
            ),
        )
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Failed, SeatId::HULL_LEAD, None)
        .unwrap();
    drop(store);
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
        .send_seat_message(target, None, "durable prompt".to_owned(), run, None, None)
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
#[expect(
    clippy::too_many_lines,
    reason = "this mounts and pages three durable runs with distinct terminal states"
)]
async fn reopened_short_history_loads_three_runs_in_chronological_order(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let hull_seat = store.hull_seat_id();
    let mut ids = Vec::new();
    use hull_core::RunState;
    for (text, state) in [
        ("older message", RunState::Failed),
        ("middle message", RunState::Interrupted),
        ("partial reply", RunState::Cancelled),
    ] {
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: hull_seat,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: text.to_owned(),
                    }],
                ),
            )
            .unwrap();
        store.finish_run(run, state, hull_seat, None).unwrap();
        ids.push(run);
    }
    drop(store);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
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
    for expected in [2, 3] {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        });
        window
            .condition(&view, |view, _| view.rows.len() >= expected)
            .await;
    }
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
            "the persisted partial reply is marked stopped after reopening"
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let hull_seat = store.hull_seat_id();
    let mut ids = Vec::new();
    for index in 0..3 {
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: hull_seat,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let text = if index == 2 {
            "newer line\n".repeat(200)
        } else {
            format!("older {index}")
        };
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text }],
                ),
            )
            .unwrap();
        store
            .finish_run(run, hull_core::RunState::Failed, hull_seat, None)
            .unwrap();
        ids.push(run);
    }
    drop(store);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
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
                view.loaded_runs.len() >= expected && view.rows.len() >= expected
            })
            .await;
        window.update(|window, cx| {
            assert_eq!(view.read(cx).loaded_runs.len(), expected);
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        });
    }
    window.update(|_, cx| {
        let actual: Vec<_> = view.read(cx).rows.iter().map(|row| row.run).collect();
        assert_eq!(actual, ids);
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

struct OversizedOnlyTranscriptFixture {
    _root: tempfile::TempDir,
    _executor: tokio::runtime::Runtime,
    data: RuntimeProjectData,
    run: RunId,
    message: Message,
}

fn oversized_only_transcript_fixture() -> OversizedOnlyTranscriptFixture {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let run = RunId::new();
    let message = oversized_mixed_message();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    drop(store);
    let (executor, data) = open_fragmented_history_project(root.path());
    OversizedOnlyTranscriptFixture {
        _root: root,
        _executor: executor,
        data,
        run,
        message,
    }
}

struct OversizedTranscriptFixture {
    root: tempfile::TempDir,
    _executor: tokio::runtime::Runtime,
    data: RuntimeProjectData,
    run: RunId,
    large: Message,
    before: MessageId,
    after: MessageId,
}

fn oversized_transcript_fixture() -> OversizedTranscriptFixture {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let run = RunId::new();
    let large = oversized_mixed_message();
    assert!(serde_json::to_vec(&large).unwrap().len() > 1_048_576);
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
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(run, AttemptId::FIRST, &before)
        .unwrap();
    store
        .append_transcript(run, AttemptId::FIRST, &large)
        .unwrap();
    store
        .append_transcript(run, AttemptId::FIRST, &after)
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    drop(store);
    let (executor, data) = open_fragmented_history_project(root.path());
    OversizedTranscriptFixture {
        root,
        _executor: executor,
        data,
        run,
        large,
        before: before.id(),
        after: after.id(),
    }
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

fn host_transcript_view<'a>(
    test_cx: &'a mut gpui::TestAppContext,
    data: &RuntimeProjectData,
) -> (
    gpui::Entity<TranscriptView>,
    &'a mut gpui::VisualTestContext,
) {
    let host = data.host_data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    })
}

async fn wait_for_first_transcript_page(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    run: RunId,
    first_message: MessageId,
) {
    window
        .condition(view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == run && row.message().id() == first_message)
                && view.current_cursor().is_some()
        })
        .await;
}

fn start_transcript_page(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    hidden_message: MessageId,
) -> Option<hull_core::TranscriptCursor> {
    let mut cursor = None;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            cursor = view.current_cursor();
            assert!(cursor.is_some());
            assert!(
                !view
                    .rows
                    .iter()
                    .any(|row| row.message().id() == hidden_message)
            );
            view.load_next_page(cx);
            assert_eq!(
                view.current_page_state(),
                TranscriptPageLoadState::LoadingNextPage
            );
            assert_eq!(view.current_cursor(), cursor);
            assert!(
                !view
                    .rows
                    .iter()
                    .any(|row| row.message().id() == hidden_message)
            );
        });
    });
    cursor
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

async fn load_fragmented_message_until_error(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    run: RunId,
    message: MessageId,
) -> TranscriptCursor {
    for _ in 0..32 {
        let (visible, cursor) = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.rows
                    .iter()
                    .any(|row| row.run == run && row.message().id() == message),
                view.current_cursor(),
            )
        });
        assert!(!visible, "malformed fragment must remain hidden");
        let cursor = cursor.expect("pending fragment retains a retry cursor");
        assert!(cursor.fragment().is_some());
        click_next_fragment_button(window);
        window
            .condition(view, |view, _| {
                view.error.is_some()
                    || view
                        .current_cursor()
                        .and_then(|cursor| cursor.fragment().map(|fragment| fragment.offset))
                        != cursor.fragment().map(|fragment| fragment.offset)
            })
            .await;
        if window.update(|_, cx| view.read(cx).error.is_some()) {
            return cursor;
        }
    }
    panic!("malformed message did not fail after bounded fragment clicks");
}

async fn wait_for_transcript_message(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    run: RunId,
    message: MessageId,
) {
    window
        .condition(view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == run && row.message().id() == message)
        })
        .await;
}

fn load_next_transcript_page(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
) {
    window.update(|_, cx| view.update(cx, |view, cx| view.load_next_page(cx)));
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
async fn oversized_mixed_message_is_validated_before_one_row_is_inserted(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let fixture = oversized_transcript_fixture();
    let run = fixture.run;
    let large_id = fixture.large.id();
    let (view, window) = host_transcript_view(test_cx, &fixture.data);
    wait_for_first_transcript_page(window, &view, run, fixture.before).await;
    let page_cursor = start_transcript_page(window, &view, large_id)
        .expect("preceding page provides a continuation cursor");
    wait_for_first_fragment_page(window, &view).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.error.is_none(),
            "first fragment failed: {:?}",
            view.error
        );
        assert!(view.loaded_runs.iter().any(|loaded| {
            loaded.metadata.run == run && loaded.next_cursor == Some(page_cursor)
        }));
        assert!(view.fragment_progress().is_some());
        assert!(!view.rows.iter().any(|row| row.message().id() == large_id));
        assert!(
            view.page_label()
                .is_some_and(|label| label.contains("memory proportional"))
        );
    });
    load_fragmented_message_to_completion(window, &view, run, large_id).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.error.is_none(),
            "transcript page failed: {:?}",
            view.error
        );
        assert_one_transcript_message(view, run, large_id, &fixture.large);
    });
    load_next_transcript_page(window, &view);
    wait_for_transcript_message(window, &view, run, fixture.after).await;
    window.update(|_, cx| {
        assert_transcript_order(
            view.read(cx),
            run,
            [fixture.before, large_id, fixture.after],
        )
    });
}

#[gpui::test]
async fn initial_oversized_only_message_requires_visible_fragment_continuation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let fixture = oversized_only_transcript_fixture();
    let run = fixture.run;
    let message = fixture.message.id();
    let (view, window) = host_transcript_view(test_cx, &fixture.data);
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
    load_fragmented_message_to_completion(window, &view, run, message).await;
    window.update(|_, cx| {
        assert_one_transcript_message(view.read(cx), run, message, &fixture.message)
    });
}

#[gpui::test]
async fn malformed_oversized_message_stays_hidden_and_keeps_its_cursor(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let fixture = oversized_transcript_fixture();
    let run = fixture.run;
    let large_id = fixture.large.id();
    let before_id = fixture.before;
    let sql = format!(
        "UPDATE transcripts SET message_json = substr(message_json, 1, length(message_json) - 1) || 'x' WHERE message_id = '{}'; SELECT changes();",
        large_id
    );
    let output = std::process::Command::new("sqlite3")
        .arg(fixture.root.path().join("hull.sqlite"))
        .arg(sql)
        .output()
        .expect("sqlite3 is available for the malformed-record fixture");
    assert!(output.status.success(), "malformed fixture update failed");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1");

    let (view, window) = host_transcript_view(test_cx, &fixture.data);
    wait_for_first_transcript_page(window, &view, run, before_id).await;
    assert!(start_transcript_page(window, &view, large_id).is_some());
    wait_for_first_fragment_page(window, &view).await;
    let retry_cursor = load_fragmented_message_until_error(window, &view, run, large_id).await;
    assert!(
        retry_cursor
            .fragment()
            .is_some_and(|fragment| fragment.offset > 0),
        "final parse failure follows at least one valid fragment"
    );
    assert_failed_final_fragment_retry(window, &view, run, large_id, retry_cursor).await;
}

async fn assert_failed_final_fragment_retry(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    run: RunId,
    message: MessageId,
    cursor: TranscriptCursor,
) {
    window
        .condition(view, |view, _| {
            view.error.is_some()
                && view.current_cursor() == Some(cursor)
                && view.rows.iter().all(|row| row.message().id() != message)
                && view.loaded_runs.iter().any(|loaded| {
                    loaded.metadata.run == run && !loaded.page_load_state.is_loading()
                })
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.error,
            Some("This transcript message is incomplete or invalid and remains hidden. Retry to reload it.")
        );
        assert!(!view.rows.iter().any(|row| row.message().id() == message));
        assert_eq!(
            view.fragment_progress().map(|(offset, _)| offset),
            cursor.fragment().map(|fragment| fragment.offset)
        );
    });
    window.update(|_, cx| view.update(cx, |view, cx| view.retry_load(cx)));
    window
        .condition(view, |view, _| view.current_page_state().is_loading())
        .await;
    window
        .condition(view, |view, _| {
            view.error.is_some()
                && !view.current_page_state().is_loading()
                && view.current_cursor() == Some(cursor)
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.rows.iter().any(|row| row.message().id() == message));
        assert_eq!(
            view.fragment_progress().map(|(offset, _)| offset),
            cursor.fragment().map(|fragment| fragment.offset)
        );
    });
}

#[gpui::test]
async fn cancelling_fragment_page_on_seat_switch_never_publishes_partial_message(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let fixture = oversized_transcript_fixture();
    let run = fixture.run;
    let large_id = fixture.large.id();
    let before_id = fixture.before;
    let data = fixture.data.host_data();
    let (view, window) = host_transcript_view(test_cx, &fixture.data);
    wait_for_first_transcript_page(window, &view, run, before_id).await;
    assert!(start_transcript_page(window, &view, large_id).is_some());
    let alternate = SeatViewTarget {
        project: Some(fixture.data.project()),
        seat: SeatId::new(),
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_target(data.clone(), alternate, "Other seat".into(), None, cx);
            assert_eq!(view.target, alternate);
            assert!(view.rows.is_empty());
        });
    });
    window
        .condition(&view, |view, _| {
            view.target == alternate
                && view.rows.iter().all(|row| row.message().id() != large_id)
                && view.error.is_some()
        })
        .await;
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.target, alternate);
        assert!(view.rows.is_empty());
    });
}
