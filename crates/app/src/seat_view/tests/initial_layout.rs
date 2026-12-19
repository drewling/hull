use super::*;
use std::time::Duration;

#[gpui::test]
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
fn opening_a_seat_shows_its_last_reading_until_the_model_changes(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        hull_runtime::testing::with_usage(text_turn("Response"), 10, 1),
    ]));
    let (runtime, data, _, _, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let target = SeatViewTarget {
        project: None,
        seat: runtime.hull_seat_id(),
    };
    let run = RunId::new();
    executor.block_on(async {
        let crate::runtime_data::SeatMessageResult::Started(started) = data
            .host_data()
            .send_seat_message(target, None, "Hello".into(), run, Vec::new(), false)
            .await
            .unwrap()
        else {
            panic!("run starts");
        };
        started.completion.await.unwrap().unwrap();
    });
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(data.host_data(), target, None, window, cx).unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            // Runtime keeps the finished run's reading, so a seat opened later shows it as
            // previous rather than unknown.
            let crate::transcript::ContextUsage::Previous(reading) =
                view.transcript.read(cx).context_usage()
            else {
                panic!("an idle seat shows its last reading as previous");
            };
            assert_eq!(
                view.context_usage,
                crate::transcript::ContextUsage::Previous(reading)
            );
            view.transcript.update(cx, |transcript, cx| {
                transcript.settle_context_usage(run, cx)
            });
            assert_eq!(
                view.transcript.read(cx).context_usage(),
                crate::transcript::ContextUsage::Latest(reading)
            );
            let composer = view.composer.clone();
            let target = crate::composer_pill::ModelChoiceTarget::Configured(
                hull_core::SeatModelRoute::new("alternate-route").unwrap(),
            );
            view.on_composer_event(
                &composer,
                &crate::composer_pill::ComposerEvent::ModelChanged(target),
                window,
                cx,
            );
            assert_eq!(
                view.transcript.read(cx).context_usage(),
                crate::transcript::ContextUsage::Unknown
            );
            assert_eq!(view.context_usage, crate::transcript::ContextUsage::Unknown);
        })
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
