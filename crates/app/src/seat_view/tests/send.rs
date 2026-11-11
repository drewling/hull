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
            root: root.to_owned(),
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
        project: Some(project),
        seat: seat_id,
    };
    (runtime, data, target, seat)
}

#[gpui::test]
fn focusing_a_seat_opens_keyboard_focus_in_the_composer(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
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
    reason = "This verifies cleanup and preservation across sequential send outcomes and newer composer work."
)]
fn seat_send_clears_only_after_completed_run_and_preserves_newer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            window,
            cx,
        )
        .unwrap();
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
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, failed_run, "spoken words".to_owned());
            view.apply_send_result(Err("temporary send failure".to_owned()), failed_run, cx);
            assert_eq!(view.editor.read(cx).value(), "spoken words");

            view.composer_sending = true;
            view.apply_send_result(
                Ok(crate::runtime_data::SeatMessageResult::Compacted),
                failed_run,
                cx,
            );

            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert!(!view.composer_sending);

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

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unknown_run_blocks_send_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.current_run = ViewAvailability::Unknown;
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
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let data = view.project_seat.as_ref().unwrap().0.clone();
            let seat = view.target.seat;
            let picker = view.model_picker.as_ref().unwrap();
            picker.update(cx, |picker, cx| {
                picker.set_target(data.clone(), None, cx);
                picker.set_target(data, Some(seat), cx);
            });
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });

            assert_eq!(
                picker.read(cx).first_load_blocker(),
                Some("Waiting for the model to load.")
            );
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert_eq!(
                view.composer_error.as_deref(),
                Some("Waiting for the model to load.")
            );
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
    )
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "This verifies the Stop control cancels an in-flight provider stream and clears the active run."
)]
async fn stop_button_cancels_an_active_seat_run(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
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
            root: directory.path().to_owned(),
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
    let run = RunId::new();
    let initial_generate = {
        let runtime = runtime.clone();
        tokio_runtime.spawn(async move {
            runtime
                .submit(RuntimeCommand::Generate {
                    command_id: CommandId::new(),
                    run,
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
        project: Some(project),
        seat: seat_id,
    };
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Seat stop test",
    );
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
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

#[gpui::test]
fn completed_send_result_keeps_a_newer_attached_stream(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data, seat)),
            root.path().join("preferences.json"),
            window,
            cx,
        )
    });
    let old = RunId::new();
    let newer = RunId::new();
    let (_active_completion, completion) = tokio::sync::oneshot::channel();
    let (finished, old_completion) = tokio::sync::oneshot::channel();
    finished.send(Ok(RunState::Completed)).unwrap();
    let started = |run, completion| {
        let (_output, provisional) = tokio::sync::broadcast::channel(8);
        crate::runtime_data::StartedRun {
            project: target.project,
            task: None,
            owner: target.seat,
            run,
            attempt: hull_core::AttemptId::FIRST,
            tool_activity: None,
            provisional,
            completion,
        }
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(started(newer, completion), None, cx);
            view.apply_send_result(
                Ok(crate::runtime_data::SeatMessageResult::Started(started(
                    old,
                    old_completion,
                ))),
                old,
                cx,
            );
            assert_eq!(view.stream_run, Some(newer));
            assert_eq!(view.current_run, ViewAvailability::Available(Some(newer)));
        })
    });
}

#[gpui::test]
async fn failed_run_observation_keeps_the_draft_without_offering_retry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_, data, target, seat) = send_test_fixture(root.path(), &executor);
    let host = data.host_data();
    let (_, provisional) = host.subscribe_run_streams();
    let run = RunId::new();
    let observed = host
        .observe_admitted_run(
            hull_runtime::RunAdmitted {
                project: target.project,
                task: None,
                owner: target.seat,
                run,
                attempt: hull_core::AttemptId::FIRST,
            },
            provisional,
        )
        .unwrap();
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            host,
            target,
            Some((data, seat)),
            root.path().join("preferences.json"),
            window,
            cx,
        )
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("keep this draft", window, cx)
            });
            view.record_pending_sent_draft(target, run, "keep this draft".into());
            view.attach_started_run(observed, None, cx);
        })
    });
    window
        .condition(&view, |view, _| view.composer_error.is_some())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.composer_error
                .as_deref()
                .unwrap()
                .contains("Check the conversation")
        );
        assert!(view.pending_sent_draft.is_none());
        assert_eq!(view.editor.read(cx).value(), "keep this draft");
    });
}

#[gpui::test]
async fn observed_stop_preserves_the_draft_and_shows_stopped(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            root.path().join("preferences.json"),
            window,
            cx,
        )
    });
    let (_, provisional) = data.host_data().subscribe_run_streams();
    let (finished, completion) = tokio::sync::oneshot::channel();
    finished.send(Ok(RunState::Cancelled)).unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("keep this draft", window, cx)
            });
            view.attach_started_run(
                crate::runtime_data::StartedRun {
                    project: target.project,
                    task: None,
                    owner: target.seat,
                    run: RunId::new(),
                    attempt: hull_core::AttemptId::FIRST,
                    tool_activity: None,
                    provisional,
                    completion,
                },
                None,
                cx,
            );
        });
    });
    window
        .condition(&view, |view, _| view.composer_notice.is_some())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.composer_notice.as_deref(), Some("Stopped"));
        assert!(view.composer_error.is_none());
        assert_eq!(view.editor.read(cx).value(), "keep this draft");
    });
}
