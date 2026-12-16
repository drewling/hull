use super::*;
use futures_util::future::{Either, select};
use std::time::Duration;

#[gpui::test]
async fn already_open_project_seat_shows_fast_external_run(cx: &mut gpui::TestAppContext) {
    use hull_core::{ContentBlock, Message, MessageId, Role, TaskId};
    use hull_runtime::SeatMessageExecution;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut turn = text_turn("Fast external reply");
    turn.insert(
        1,
        Ok(hull_runtime::ProviderEvent::Usage(hull_core::TokenUsage {
            input: 10_000,
            ..hull_core::TokenUsage::default()
        })),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![turn]));
    let (runtime, data, target, seat, route) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let project = target.project.unwrap();
    let task = TaskId::new();
    executor
        .block_on(runtime.create_task(project, task, "External work".into(), target.seat))
        .unwrap();
    let host = data.host_data();
    let refreshed_data = data.clone();
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(host, target, Some((data, seat)), window, cx).unwrap(),
    });
    let transcript = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        transcript(harness.read(cx).view.read(cx))
    });
    window
        .condition(&transcript, |view, _| {
            crate::transcript::tests::diagnostic(view, Some("Fast external reply"))
                .contains("history=Loaded")
        })
        .await;

    let run = RunId::new();
    executor
        .block_on(runtime.generate(
            target.seat,
            SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: None,
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Report".into(),
                }],
            )],
            None,
        ))
        .unwrap();
    window
        .condition(&transcript, |view, _| {
            crate::transcript::tests::settled_copy_target(view, "Fast external reply").is_some()
        })
        .await;
    let chat = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&chat, |chat, _| {
            matches!(
                chat.context_usage,
                hull_runtime::ContextUsageState::Reported(usage) if usage.tokens.input == 10_000
            )
        })
        .await;

    // The finished run leaves the seat with no active run, which refreshes the same chat.
    let finished = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.seat == target.seat)
        .unwrap();
    window.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.set_target(
                refreshed_data.host_data(),
                target,
                Some((refreshed_data.clone(), finished)),
                window,
                cx,
            )
            .unwrap();
        });
    });
    window.run_until_parked();
    assert!(
        chat.read_with(window, |chat, _| matches!(
            chat.context_usage,
            hull_runtime::ContextUsageState::Reported(_)
        )),
        "refreshing the same chat keeps its latest reading"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The mounted chat crosses descriptor success, first-page failure and retry."
)]
async fn first_hull_history_page_must_load_before_send_even_after_descriptors_succeed(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("Prior answer"),
        text_turn("Unexpected answer"),
    ]));
    let (runtime, data, _, _, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider.clone());
    let target = SeatViewTarget {
        project: None,
        seat: runtime.hull_seat_id(),
    };
    executor.block_on(async {
        let crate::runtime_data::SeatMessageResult::Started(started) = data
            .host_data()
            .send_seat_message(
                target,
                None,
                "Prior question".into(),
                RunId::new(),
                Vec::new(),
            )
            .await
            .unwrap()
        else {
            panic!("the previous run must start");
        };
        started.completion.await.unwrap().unwrap();
    });
    assert_eq!(provider.request_count(), 1);
    let (observed, release_descriptors) =
        crate::transcript::tests::hold_descriptor_read((None, target.seat));
    let (root_view, window) = cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    let timeout = window.executor().timer(Duration::from_secs(5));
    match select(Box::pin(observed), Box::pin(timeout)).await {
        Either::Left((Ok(()), _)) => {}
        _ => panic!("descriptor read did not reach its gate"),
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
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let transcript = window.update(|_, cx| view.read(cx).transcript.clone());
    release_descriptors.send(()).unwrap();
    window
        .condition(&transcript, |transcript, _| {
            crate::transcript::tests::has_load_error(transcript)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            items.iter().any(|item| item.disabled() == Some(true)
                && item
                    .label()
                    .is_some_and(|label| label.contains("Load Hull chat history before sending"))),
            "busy first page must visibly disable send: {}; snapshots: {items:?}",
            diagnostic(view.read(cx), cx)
        );
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("Do not send yet");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .value()
                .contains("Do not send yet")
        );
        assert!(!view.read(cx).composer_sending);
    });
    assert_eq!(
        provider.request_count(),
        1,
        "descriptor success must not admit another run"
    );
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
        .condition(&transcript, |transcript, _| {
            crate::transcript::tests::has_load_error(transcript)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items.iter().any(|item| item.disabled() == Some(true)
                && item
                    .label()
                    .is_some_and(|label| label.contains("Load Hull chat history before sending"))),
            "retry keeps send disabled"
        );
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .value()
                .contains("Do not send yet")
        );
    });
    drop(guards);
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Retry")),
    )
    .await;
    let retry = snapshots
        .iter()
        .find(|item| item.label() == Some("Retry"))
        .unwrap()
        .bounds();
    window.simulate_click(retry.center(), Modifiers::default());
    window
        .condition(&transcript, |transcript, _| {
            crate::transcript::tests::settled_copy_target(transcript, "Prior answer").is_some()
        })
        .await;
    window.update(|window, cx| {
        assert!(!transcript.read(cx).is_hull_history_unresolved());
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .value()
                .contains("Do not send yet")
        );
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |_, _| provider.request_count() == 2)
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
