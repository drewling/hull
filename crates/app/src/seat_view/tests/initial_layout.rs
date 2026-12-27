use super::*;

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
            let reading = view.transcript.read(cx).context_usage();
            assert!(matches!(
                reading,
                crate::transcript::ContextUsage::Reported(_)
            ));
            assert_eq!(view.context_usage, reading);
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
