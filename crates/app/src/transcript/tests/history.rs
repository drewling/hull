use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget,
    SeatId,
};
use hull_runtime::{NewRun, Store};

fn write_host_turn(store: &Store, run: RunId, prompt: &str, reply: &str) {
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
        .finish_run(
            CommandId::new(),
            run,
            RunState::Completed,
            SeatId::HULL_LEAD,
            None,
        )
        .unwrap();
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
    write_host_turn(&store, first, "First question", "First answer");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime =
        hull_runtime::Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![])
            .unwrap();
    let data = crate::runtime_data::RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        Default::default(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx
        .add_window_view(move |_, cx| super::TranscriptView::new(data, target, "Hull".into(), cx));
    window
        .condition(&view, |view, _| view.rows.len() == 2)
        .await;
    write_host_turn(&store, second, "Second question", "Second answer");
    let (_provisional_sender, provisional) = tokio::sync::broadcast::channel(8);
    let (_completion_sender, completion) = tokio::sync::oneshot::channel();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(
                crate::runtime_data::StartedRun {
                    project: None,
                    task: None,
                    owner: SeatId::HULL_LEAD,
                    run: second,
                    attempt: AttemptId::FIRST,
                    tool_activity: None,
                    provisional,
                    completion,
                },
                None,
                cx,
            )
        })
    });
    window
        .condition(&view, |view, _| view.rows.len() == 4)
        .await;
    window.update(|_, cx| {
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
                (first, "First question".into()),
                (first, "First answer".into()),
                (second, "Second question".into()),
                (second, "Second answer".into())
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
    write_host_turn(&store, first, "Original", "Answer");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime =
        hull_runtime::Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![])
            .unwrap();
    let data = crate::runtime_data::RuntimeHostData::for_test(
        runtime,
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        Default::default(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx
        .add_window_view(move |_, cx| super::TranscriptView::new(data, target, "Hull".into(), cx));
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
                        ) == Some(label)
                    })
            })
            .await;
    }
    let retry = RunId::new();
    write_host_turn(&store, retry, "Retry", "New answer");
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
