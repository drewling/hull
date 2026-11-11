use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ResponseUsage, Role, RunId, RunState,
    RunTarget, SeatId, TokenUsage,
};
use hull_runtime::{NewRun, Store};

fn write_host_turn(store: &Store, run: RunId, prompt: &str, reply: &str, state: RunState) {
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    for (role, text) in [(Role::User, prompt), (Role::Assistant, reply)] {
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                Message::new(
                    MessageId::new(),
                    role,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
            )
            .unwrap();
    }
    store
        .finish_run(CommandId::new(), run, state, SeatId::HULL_LEAD, None)
        .unwrap();
}

fn host_data(
    store: &Store,
    root: &std::path::Path,
) -> (
    crate::runtime_data::RuntimeHostData,
    tokio::runtime::Runtime,
) {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime =
        hull_runtime::Runtime::new(store.clone(), root.join("artifacts"), vec![], vec![]).unwrap();
    let data = crate::runtime_data::RuntimeHostData::for_test(
        runtime,
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        Default::default(),
    );
    (data, executor)
}

fn completed_host_run(run: RunId) -> crate::runtime_data::StartedRun {
    let (_, provisional) = tokio::sync::broadcast::channel(8);
    let (_, completion) = tokio::sync::oneshot::channel();
    crate::runtime_data::StartedRun {
        project: None,
        task: None,
        owner: SeatId::HULL_LEAD,
        run,
        attempt: AttemptId::FIRST,
        tool_activity: None,
        provisional,
        completion,
    }
}

fn assert_visible_messages(
    window: &mut gpui::Window,
    cx: &mut gpui::App,
    users: usize,
    assistants: usize,
) {
    window.draw(cx).clear(cx);
    let snapshots = gpui_kit::base::test_support::snapshots(window);
    for (role, expected) in [("from You", users), ("from Assistant", assistants)] {
        let labels = snapshots
            .iter()
            .filter_map(|snapshot| snapshot.label())
            .filter(|label| label.ends_with(role))
            .collect::<Vec<_>>();
        assert_eq!(labels.len(), expected);
        assert_eq!(
            labels
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            expected
        );
    }
}

#[gpui::test]
async fn host_history_restores_latest_response_usage(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let first = RunId::new();
    write_host_turn(&store, first, "Question", "Answer", RunState::Completed);
    store
        .record_usage(&ResponseUsage {
            run: first,
            attempt: AttemptId::FIRST,
            seat: SeatId::HULL_LEAD,
            project: None,
            mission: None,
            model: "gpt-6-luna".to_owned(),
            tokens: TokenUsage {
                input: 100,
                output: 20,
                cache_read: Some(5),
                cache_write: Some(0),
                cache_write_details: None,
            },
            cost_microusd: None,
        })
        .unwrap();
    let (data, _executor) = host_data(&store, root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        super::TranscriptView::new(data, target, "Hull".into(), window, cx)
    });
    window
        .condition(&view, |view, _| view.rows.len() == 2)
        .await;
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).context_usage(),
            Some(hull_runtime::ContextUsage {
                last_response_tokens: Some(125),
                context_window_tokens: None,
                cache_hit_percent: None,
            })
        );
    });
}

#[gpui::test]
async fn consecutive_host_turns_stay_chronological_after_admission(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let first = RunId::new();
    let second = RunId::new();
    let prompt = "Repeated question";
    let first_answer = "First answer\n```rust\nlet first = 1;\n```";
    let second_answer = "Second answer\n```rust\nlet second = 2;\n```";
    write_host_turn(&store, first, prompt, first_answer, RunState::Completed);
    let (data, _executor) = host_data(&store, root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        super::TranscriptView::new(data, target, "Hull".into(), window, cx)
    });
    window
        .condition(&view, |view, _| view.rows.len() == 2)
        .await;
    write_host_turn(&store, second, prompt, second_answer, RunState::Completed);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(completed_host_run(second), None, cx)
        });
    });
    window
        .condition(&view, |view, _| view.rows.len() == 4)
        .await;
    window.update(|window, cx| {
        assert_visible_messages(window, cx, 2, 2);
        let code_labels = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .filter(|label| label.starts_with("Copy code block"))
            .collect::<Vec<_>>();
        assert_eq!(code_labels.len(), 2);
        assert_ne!(code_labels.first(), code_labels.last());
        let view = view.read(cx);
        let rows = view
            .rows
            .iter()
            .filter_map(|row| {
                row.message()
                    .map(|message| (row.run, super::message_text(message)))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            vec![
                (first, "Repeated question".into()),
                (first, first_answer.into()),
                (second, "Repeated question".into()),
                (second, second_answer.into())
            ]
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises completion races and chronological transcript outcomes through view actions."
)]
async fn completed_stream_refreshes_empty_failed_and_stopped_runs(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let first = RunId::new();
    write_host_turn(&store, first, "Original", "Answer", RunState::Completed);
    let (data, _executor) = host_data(&store, root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        super::TranscriptView::new(data, target, "Hull".into(), window, cx)
    });
    window
        .condition(&view, |view, _| view.rows.len() == 2)
        .await;

    for (state, label) in [
        (RunState::Failed, "Run failed"),
        (RunState::Cancelled, "Run stopped"),
    ] {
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
        let (_sender, provisional) = tokio::sync::broadcast::channel(8);
        let (completion_sender, completion) = tokio::sync::oneshot::channel();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.attach_started_run(
                    crate::runtime_data::StartedRun {
                        project: None,
                        task: None,
                        owner: SeatId::HULL_LEAD,
                        run,
                        attempt: AttemptId::FIRST,
                        tool_activity: None,
                        provisional,
                        completion,
                    },
                    None,
                    cx,
                );
            })
        });
        window
            .condition(&view, |view, _| {
                view.loaded_runs
                    .iter()
                    .all(|run| !run.page_load_state.is_loading())
            })
            .await;
        store
            .finish_run(CommandId::new(), run, state, SeatId::HULL_LEAD, None)
            .unwrap();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.refresh_from_durable_event(cx);
                view.refresh_run_content(run, cx);
            });
        });
        completion_sender.send(Ok(state)).unwrap();
        window
            .condition(&view, |view, _| {
                view.rows
                    .iter()
                    .position(|row| row.run == run)
                    .is_some_and(|index| {
                        crate::transcript::presentation::transcript_run_outcome(
                            &view.rows,
                            &view.loaded_runs,
                            index,
                            &super::super::repeated_prompts::repeated_failed_prompts(
                                &view.rows,
                                &view.loaded_runs,
                            ),
                        ) == Some(label)
                    })
            })
            .await;
    }
    let retry = RunId::new();
    write_host_turn(&store, retry, "Retry", "New answer", RunState::Completed);
    let (_sender, provisional) = tokio::sync::broadcast::channel(8);
    let (_completion_sender, completion) = tokio::sync::oneshot::channel();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(
                crate::runtime_data::StartedRun {
                    project: None,
                    task: None,
                    owner: SeatId::HULL_LEAD,
                    run: retry,
                    attempt: AttemptId::FIRST,
                    tool_activity: None,
                    provisional,
                    completion,
                },
                None,
                cx,
            );
        })
    });
    window
        .condition(&view, |view, _| view.rows.len() == 6)
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.rows.len(), 6);
        assert_eq!(view.rows[0].run, first);
        assert_eq!(view.rows[1].run, first);
        assert!(matches!(
            view.rows[2].kind,
            super::TranscriptRowKind::Outcome
        ));
        assert!(matches!(
            view.rows[3].kind,
            super::TranscriptRowKind::Outcome
        ));
        assert!(view.rows[2].message().is_none());
        assert!(view.rows[3].message().is_none());
        assert_eq!(view.rows[4].run, retry);
        assert_eq!(view.rows[5].run, retry);
    });
}

#[test]
fn hull_lead_history_shows_project_free_transcript() {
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
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Host response".into(),
                }],
            ),
        )
        .unwrap();
    drop(store);
    let host = RuntimeHost::start_at(root.path().to_owned()).unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let data = host.data();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        assert!(data.load_projects(0, 10).await.unwrap().projects.is_empty());
        let runs = data.load_seat_transcript_runs(target).await.unwrap();
        assert!(
            runs.iter()
                .any(|entry| entry.run == run && entry.task.is_none())
        );
        let page = data
            .load_transcript_content_page(target, run, None)
            .await
            .unwrap();
        assert_eq!(page.project, None);
        assert!(page.blocks.iter().any(|block| {
            block.message.content().iter().any(
                |content| matches!(content, ContentBlock::Text { text } if text == "Host response"),
            )
        }));
    });
}

#[gpui::test]
async fn retry_keeps_one_visible_prompt_and_preserves_the_failed_attempt(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let failed = RunId::new();
    let prompt = "Repeat request";
    write_host_turn(&store, failed, prompt, "Partial reply", RunState::Failed);
    let (data, _executor) = host_data(&store, root.path());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        super::TranscriptView::new(data, target, "Hull".into(), window, cx)
    });
    window
        .condition(&view, |view, _| view.rows.len() == 2)
        .await;
    let retry = RunId::new();
    write_host_turn(&store, retry, prompt, "Final reply", RunState::Completed);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(completed_host_run(retry), None, cx)
        });
    });
    window
        .condition(&view, |view, _| view.rows.len() == 4)
        .await;
    window.update(|window, cx| {
        assert_visible_messages(window, cx, 1, 2);
        let transcript = view.read(cx);
        assert_eq!(
            super::super::presentation::transcript_run_outcome(
                &transcript.rows,
                &transcript.loaded_runs,
                1,
                &super::super::repeated_prompts::repeated_failed_prompts(
                    &transcript.rows,
                    &transcript.loaded_runs,
                ),
            ),
            Some("Earlier attempt failed · retried")
        );
        assert_eq!(
            transcript.loaded_runs[0].metadata.state,
            Some(RunState::Failed)
        );
    });
}
