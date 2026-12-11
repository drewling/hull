use super::*;
use std::time::Duration;

struct DeferredChat {
    view: Option<Entity<SeatView>>,
    settings_opened: bool,
}

impl Render for DeferredChat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(
                cx.listener(|this, _: &crate::seat_view::OpenProviderSettings, _, cx| {
                    this.settings_opened = true;
                    cx.notify();
                }),
            )
            .children(self.view.iter().cloned())
    }
}

fn fixture() -> (
    TempDir,
    tokio::runtime::Runtime,
    Runtime,
    RuntimeProjectData,
) {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(hull_runtime::open_project_free_host_runtime(
            root.path(),
            environment,
        ))
        .unwrap()
        .runtime;
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "scratch",
        root.path().to_owned(),
    );
    (root, executor, runtime, data)
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Initial load, draft focus and a later refresh are one mounted scenario."
)]
async fn hull_composer_waits_for_initial_history_before_connect_can_be_clicked(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, executor, runtime, data) = fixture();
    let target = SeatViewTarget {
        project: None,
        seat: data.host_data().hull_seat_id(),
    };
    let (harness, window) = cx.add_window_view(|_, _| DeferredChat {
        view: None,
        settings_opened: false,
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let view = window.update(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        view
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Connect a provider")),
            "loading must not expose a moving Connect action"
        );
    });
    window.simulate_input("draft retained");
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "draft retained");
        assert!(
            !view.read(cx).composer_sending,
            "keyboard send waits for history"
        );
    });
    drop(guards);
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Connect a provider"))
        },
    )
    .await;
    let connect = snapshots
        .iter()
        .find(|item| item.label() == Some("Connect a provider"))
        .unwrap()
        .bounds();
    window.simulate_input("after loading");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "draft retainedafter loading"
        );
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|window, cx| {
        let transcript = view.read(cx).transcript.clone();
        transcript.update(cx, |transcript, cx| {
            transcript.refresh_from_durable_event(cx)
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let refreshed = items
            .iter()
            .find(|item| item.label() == Some("Connect a provider"))
            .expect("reload keeps Connect");
        assert_eq!(
            refreshed.bounds(),
            connect,
            "reload must not move the actionable composer"
        );
    });
    drop(guards);
    window.simulate_click(connect.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert!(harness.read(cx).settings_opened));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The same mounted failure and retry must retain the composer."
)]
async fn failed_initial_history_shows_retry_without_guessing_an_empty_chat(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, executor, runtime, data) = fixture();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: data.host_data().hull_seat_id(),
    };
    let (root_view, window) = cx.add_window_view(|window, cx| {
        let harness = cx.new(|_| DeferredChat {
            view: None,
            settings_opened: false,
        });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<DeferredChat>()
            .unwrap()
    });
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let view = window.update(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        harness.update(cx, |harness, cx| {
            harness.view = Some(view.clone());
            cx.notify();
        });
        view
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Connect a provider"))
        );
    });
    drop(guards);
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    // Wait for the history failure and its retry action.
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            let labelled = |text: &str| {
                items
                    .iter()
                    .any(|item| item.label().is_some_and(|label| label.contains(text)))
            };
            labelled("Load Hull chat history before sending") && labelled("Retry")
        },
    )
    .await;
    assert!(
        snapshots.iter().any(|item| item.disabled() == Some(true)
            && item
                .label()
                .is_some_and(|label| label.contains("Load Hull chat history before sending"))),
        "history failure must explain why sending is unavailable"
    );
    let editor = snapshots
        .iter()
        .find(|item| item.label() == Some("Message Hull"))
        .unwrap()
        .bounds();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("keep this draft");
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
        assert!(!view.read(cx).composer_sending);
    });
    // The model error also shows a "Retry" above the transcript; the history retry is the lower one.
    let retry = snapshots
        .iter()
        .filter(|item| item.label() == Some("Retry"))
        .map(|item| item.bounds())
        .max_by(|a, b| f32::from(a.origin.y).total_cmp(&f32::from(b.origin.y)))
        .unwrap();
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.simulate_click(retry.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| {
        assert!(
            !view.read(cx).transcript.read(cx).is_empty_hull_chat(),
            "failed history is not a known-empty chat"
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            items
                .iter()
                .find(|item| item.label() == Some("Message Hull"))
                .unwrap()
                .bounds(),
            editor,
            "retry does not relocate the composer"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
        assert!(
            items.iter().any(|item| item.disabled() == Some(true)
                && item
                    .label()
                    .is_some_and(|label| label.contains("Load Hull chat history before sending"))),
            "retry must keep sending unavailable until success"
        );
    });
    drop(guards);
    let transcript = window.update(|_, cx| view.read(cx).transcript.clone());
    window
        .condition(&transcript, |transcript, _| {
            crate::transcript::tests::has_load_error(transcript)
        })
        .await;
    let (_recovered_root, recovered_executor, recovered_runtime, recovered_data) = fixture();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(recovered_data.host_data(), target, None, window, cx)
                .unwrap();
        })
    });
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
        .condition(&transcript, |transcript, _| transcript.is_empty_hull_chat())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(!items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("Load Hull chat history before sending"))
        }));
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
    });
    recovered_executor
        .block_on(recovered_runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The keyboard send crosses a deliberately held initial history read."
)]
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
    let (observed, release) =
        crate::transcript::tests::hold_descriptor_read(&data.host_data(), target);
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
