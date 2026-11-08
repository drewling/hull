use super::*;

fn send_test_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
) {
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Seat view test project".into(),
            root: Some(root.to_owned()),
        }))
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Seat view test project",
    );
    let target = SeatViewTarget {
        project,
        seat: seat_id,
        epoch: 1,
    };
    (runtime, data, target, seat)
}

#[gpui::test]
fn focusing_a_seat_opens_keyboard_focus_in_the_composer(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| SeatView::new(data, None, target, seat, &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "the composer editor owns focus after opening a seat"
        );
    });

    drop(view);
    drop(runtime);
    drop(executor);
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "This verifies cleanup and preservation across sequential send outcomes and newer composer or voice work."
)]
fn seat_send_clears_only_after_completed_run_and_preserves_newer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    let failed_run = RunId::new();

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("spoken words", window, editor_cx);
            });
            view.composer_sending = true;
            view.voice.state = crate::voice_capture::VoiceState::Draft;
            view.voice.previous_text = Some("prior draft".to_owned());
            view.voice.inserted_text = Some("spoken words".to_owned());
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, failed_run, "spoken words".to_owned());
            view.apply_send_result(Err("temporary send failure".to_owned()), failed_run, cx);
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Draft
            ));
            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert_eq!(view.voice.previous_text.as_deref(), Some("prior draft"));
            assert_eq!(view.voice.inserted_text.as_deref(), Some("spoken words"));

            view.composer_sending = true;
            view.apply_send_result(
                Ok(crate::shell::runtime_data::SeatMessageResult::Compacted),
                failed_run,
                cx,
            );

            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert!(!view.composer_sending);
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Draft
            ));
            assert_eq!(view.voice.previous_text.as_deref(), Some("prior draft"));
            assert_eq!(view.voice.inserted_text.as_deref(), Some("spoken words"));
            assert!(view.voice.context.is_none());

            let completed_run = RunId::new();
            view.record_pending_sent_draft(target, completed_run, "spoken words".to_owned());
            view.apply_run_transition(target, completed_run, RunState::Failed, cx);
            assert_eq!(view.editor.read(cx).value(), "spoken words");
            view.apply_run_transition(target, completed_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "");
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Idle
            ));
            assert!(view.voice.previous_text.is_none());
            assert!(view.voice.inserted_text.is_none());
            assert!(view.voice.context.is_none());
        });
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("submitted text", window, editor_cx);
            });
        });
    });
    window.run_until_parked();
    let edited_run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, edited_run, "submitted text".to_owned());
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("newer draft", window, editor_cx);
            });
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_run_transition(target, edited_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "newer draft");
        });
    });

    let voice_run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("submitted before capture", window, editor_cx);
            });
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            view.record_pending_sent_draft(
                target,
                voice_run,
                "submitted before capture".to_owned(),
            );
        });
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_run_transition(target, voice_run, RunState::Completed, cx);
            view.voice.state = crate::voice_capture::VoiceState::Starting;
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "submitted before capture");
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Starting
            ));
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unknown_run_blocks_send_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.seat.current_run = ViewAvailability::Unknown;
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert!(!view.composer_sending);
            assert!(view.message_task.is_none());
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn seat_send_waits_for_initial_model_selection(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let data = view.data.clone();
            let seat = view.target.seat;
            view.model_picker.update(cx, |picker, cx| {
                picker.set_target(data, Some(seat), cx);
            });
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });

            assert_eq!(
                view.model_picker.read(cx).first_load_blocker(),
                Some("Waiting for the model to load.")
            );
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert!(!view.composer_sending);
            assert!(view.message_task.is_none());
        });

        window.draw(cx).clear(cx);
        let send_disabled = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                snapshot.role() == Some(gpui::Role::Button)
                    && snapshot
                        .label()
                        .is_some_and(|label| label.starts_with("Send message unavailable:"))
            })
            .map(|snapshot| snapshot.disabled());
        assert_eq!(send_disabled, Some(Some(true)));
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn provider_recovery_stays_blocking_during_model_reload(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let data = view.data.clone();
            let seat_id = view.target.seat;
            view.model_picker.update(cx, |picker, cx| {
                picker.set_target(data, Some(seat_id), cx);
            });
        });
    });
    window.run_until_parked();

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            {
                let picker = view.model_picker.read(cx);
                assert!(picker.status.is_none());
                assert_eq!(picker.error, None);
                assert_ne!(picker.label(), "Model unknown");
            }

            view.provider_recovery = Some(super::super::provider_recovery::Feedback {
                message: "Add a provider in Settings to start work.".to_owned(),
                action_label: "Refresh settings".to_owned(),
                actions: vec![],
                blocks_send: true,
            });
            view.model_picker
                .update(cx, |picker, cx| picker.set_open(true, cx));
            {
                let picker = view.model_picker.read(cx);
                assert_eq!(
                    picker.status.as_deref(),
                    Some(crate::shell::runtime_data::model_picker::LOADING_MODEL_STATUS)
                );
                assert_eq!(picker.submission_blocker(), None);
                assert_eq!(picker.first_load_blocker(), None);
                assert_eq!(
                    view.composer_send_disabled_reason(picker).as_deref(),
                    Some("Add a provider in Settings to start work.")
                );
            }
            assert!(view.provider_recovery_blocks_send_now(cx));
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert!(!view.composer_sending);
            assert!(view.message_task.is_none());
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

struct BlockingSeatProvider {
    started: Arc<Notify>,
    cancelled_streams: Arc<AtomicUsize>,
}

struct ActiveStreamDrop {
    cancelled_streams: Arc<AtomicUsize>,
}

impl Drop for ActiveStreamDrop {
    fn drop(&mut self) {
        self.cancelled_streams.fetch_add(1, Ordering::SeqCst);
    }
}

impl Provider for BlockingSeatProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let cancelled_streams = self.cancelled_streams.clone();
        Box::pin(async move {
            let response = stream::once(async move {
                let _stream_drop = ActiveStreamDrop { cancelled_streams };
                started.notify_one();
                std::future::pending::<()>().await;
                Ok(ProviderEvent::Completed)
            });
            Ok(Box::pin(response) as ProviderStream)
        })
    }
}

fn seat_stop_test_route() -> Route {
    Route::new(
        RouteId::from("seat-stop-test-route"),
        ProviderId::from("seat-stop-test-provider"),
        "https://example.invalid",
        "fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    )
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "This verifies the Stop control cancels an in-flight provider stream and clears the active run."
)]
async fn stop_button_cancels_an_active_seat_run(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let directory = TempDir::new().unwrap();
    let artifact_root = directory.path().join("artifacts");
    let database = directory.path().join("hull.sqlite3");
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    let provider_started = Arc::new(Notify::new());
    let cancelled_streams = Arc::new(AtomicUsize::new(0));
    let store = Store::open(&database).unwrap();
    let runtime = Runtime::new(
        store,
        &artifact_root,
        vec![seat_stop_test_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("seat-stop-test-provider"),
            name: "seat-stop-fixture".into(),
            adapter: Arc::new(BlockingSeatProvider {
                started: provider_started.clone(),
                cancelled_streams: cancelled_streams.clone(),
            }),
        }],
    )
    .unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    tokio_runtime
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Seat stop test".into(),
            root: Some(directory.path().to_owned()),
        }))
        .unwrap();
    tokio_runtime
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
        .unwrap();
    tokio_runtime
        .block_on(runtime.submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Active work".into(),
            queue_item: QueueItemId::new(),
            owner: seat_id,
        }))
        .unwrap();
    tokio_runtime
        .block_on(runtime.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat_id,
            0,
            DeliveryPolicy::Paused,
        ))
        .unwrap();
    tokio_runtime
        .block_on(runtime.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat_id,
            1,
            DeliveryPolicy::Automatic,
        ))
        .unwrap();

    let run = RunId::new();
    let initial_generate = {
        let runtime = runtime.clone();
        tokio_runtime.spawn(async move {
            runtime
                .submit(RuntimeCommand::Generate {
                    command_id: CommandId::new(),
                    run,
                    attempt: AttemptId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    owner: seat_id,
                    route: RouteId::from("seat-stop-test-route"),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/stop.toml").unwrap(),
                        ContentHash::sha256(b"seat stop fixture route"),
                    ),
                    messages: Vec::new(),
                    effort: None,
                    max_output_tokens: Some(8),
                })
                .await
        })
    };
    tokio_runtime
        .block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                provider_started.notified(),
            )
            .await
        })
        .expect("fake provider entered its active stream within 10 seconds");

    let seat = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let target = SeatViewTarget {
        project,
        seat: seat_id,
        epoch: 1,
    };
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Seat stop test",
    );
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| SeatView::new(data, None, target, seat, &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let stop_bounds = window
        .debug_bounds("seat-view-stop-run")
        .expect("an active seat run exposes its Stop control");
    window.simulate_click(stop_bounds.center(), Modifiers::default());
    window
        .condition(&view, |_, _| cancelled_streams.load(Ordering::SeqCst) == 1)
        .await;

    assert!(tokio_runtime.block_on(initial_generate).unwrap().is_err());
    let stopped = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    assert!(matches!(
        &stopped.seats[0].current_run,
        ViewAvailability::Available(None)
    ));
    tokio_runtime
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
