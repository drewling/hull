use super::*;

struct GatedSeatProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
    calls: Arc<AtomicUsize>,
    cancelled_streams: Arc<AtomicUsize>,
}

struct GatedStreamDrop {
    cancelled_streams: Arc<AtomicUsize>,
    completed: bool,
}

impl Drop for GatedStreamDrop {
    fn drop(&mut self) {
        if !self.completed {
            self.cancelled_streams.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Provider for GatedSeatProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        let calls = self.calls.clone();
        let cancelled_streams = self.cancelled_streams.clone();
        Box::pin(async move {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("held input accepted".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                let in_progress =
                    stream::iter(vec![Ok(ProviderEvent::TextDelta("active response".into()))]);
                let completion = stream::once(async move {
                    let mut stream_drop = GatedStreamDrop {
                        cancelled_streams,
                        completed: false,
                    };
                    started.notify_one();
                    release.notified().await;
                    stream_drop.completed = true;
                    Ok(ProviderEvent::Completed)
                });
                Ok(Box::pin(in_progress.chain(completion)) as ProviderStream)
            }
        })
    }
}

fn takeover_test_route() -> Route {
    Route::new(
        RouteId::from("seat-takeover-test-route"),
        ProviderId::from("seat-takeover-test-provider"),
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
    reason = "This verifies rendered seat actions against durable Runtime control and delivery behavior."
)]
async fn taking_control_protects_held_delivery_until_handback_and_replays_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let directory = TempDir::new().unwrap();
    let artifact_root = directory.path().join("artifacts");
    let database = directory.path().join("hull.sqlite3");
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    let delivery = HeldDeliveryId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let provider_started = Arc::new(Notify::new());
    let provider_release = Arc::new(Notify::new());
    let cancelled_streams = Arc::new(AtomicUsize::new(0));
    let store = Store::open(&database).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        &artifact_root,
        vec![takeover_test_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("seat-takeover-test-provider"),
            name: "seat-takeover-fixture".into(),
            adapter: Arc::new(GatedSeatProvider {
                started: provider_started.clone(),
                release: provider_release.clone(),
                calls: provider_calls.clone(),
                cancelled_streams: cancelled_streams.clone(),
            }),
        }],
    )
    .unwrap();
    tokio_runtime
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Control proof".into(),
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
            None,
            0,
            DeliveryPolicy::Paused,
        ))
        .unwrap();
    tokio_runtime
        .block_on(runtime.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat_id,
            None,
            1,
            DeliveryPolicy::Automatic,
        ))
        .unwrap();

    let run = hull_core::RunId::new();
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
                    route: RouteId::from("seat-takeover-test-route"),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                        ContentHash::sha256(b"seat takeover fixture route"),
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
            tokio::time::timeout(Duration::from_secs(10), provider_started.notified()).await
        })
        .expect("fake provider entered its active stream within 10 seconds");

    let snapshot = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    let seat = snapshot.seats[0].clone();
    assert!(matches!(
        &seat.current_run,
        ViewAvailability::Available(Some(active_run)) if *active_run == run
    ));
    assert!(matches!(
        &seat.current_task,
        ViewAvailability::Available(Some(current_task)) if current_task.id == task
    ));
    let target = SeatViewTarget {
        project,
        seat: seat_id,
        epoch: 1,
    };
    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Control proof",
    );
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let seat_view_slot = Rc::new(RefCell::new(None));
    let slot = seat_view_slot.clone();
    let (_root, test_cx) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        SeatViewFocusHarness { view }
    });
    let view = seat_view_slot
        .borrow()
        .clone()
        .expect("seat view was created with the focus harness");
    view.update_in(test_cx, |view, _, cx| {
        view.apply_todo_plan(
            target,
            Ok(hull_core::TodoPlan {
                project,
                seat: seat_id,
                revision: 1,
                items: vec![hull_core::TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Verify handback".into(),
                    status: hull_core::TodoStatus::Pending,
                    blocked_reason: None,
                }],
            }),
            cx,
        );
    });
    test_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        test_cx.debug_bounds("seat-view-stop-run").is_some(),
        "an active seat run exposes its Stop control"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    // Ordinary message typing still requests control.
    test_cx.simulate_input("hello");
    test_cx
        .condition(&view, |view, _| {
            view.control_request
                .is_some_and(|request| request.request_id.is_some())
        })
        .await;
    view.update_in(test_cx, |view, window, cx| {
        view.editor.update(cx, |editor, cx| {
            editor.set_value("hello", window, cx);
        });
    });
    test_cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "hello",
            "typing into the focused composer preserves the unsent draft"
        );
    });

    view.update_in(test_cx, |view, window, cx| {
        view.editor.read(cx).focus_handle(cx).focus(window, cx);
    });
    test_cx.simulate_keystrokes("enter");
    test_cx.update(|_, cx| {
        let draft = view.read(cx).editor.read(cx).value();
        assert_eq!(
            draft.trim(),
            "hello",
            "pending-control Enter keeps the typed draft and newline semantics"
        );
        assert_eq!(
            provider_calls.load(Ordering::SeqCst),
            1,
            "pending-control Enter does not submit another message"
        );
    });
    let editor_focus = test_cx.update(|_, cx| view.read(cx).editor.read(cx).focus_handle(cx));
    test_cx.update(|window, _| {
        assert!(
            editor_focus.is_focused(window),
            "SeatView chat editor starts focused"
        );
    });
    let mut refresh_focused = false;
    for _ in 0..24 {
        let is_refresh_focused = test_cx.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Refresh")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        });
        if is_refresh_focused {
            refresh_focused = true;
            break;
        }
        test_cx.update(gpui::Window::focus_prev);
    }
    assert!(
        refresh_focused,
        "Tab order reaches the semantic Refresh button"
    );
    test_cx.update(gpui::Window::focus_prev);
    let work_plan_focused = test_cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.focused() == Some(true))
            .map(|snapshot| (snapshot.label().map(str::to_owned), snapshot.role()))
    });
    assert_eq!(
        work_plan_focused,
        Some((
            Some("Expand work plan".to_owned()),
            Some(gpui::Role::Button)
        )),
        "reverse traversal from Refresh reaches the semantic Work plan button"
    );
    let space = gpui::Keystroke::parse("space").expect("valid Space key");
    test_cx.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    test_cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
    let work_plan_expanded = test_cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .any(|snapshot| {
                snapshot.label() == Some("Collapse work plan")
                    && snapshot.role() == Some(gpui::Role::Button)
                    && snapshot.focused() == Some(true)
            })
    });
    assert!(
        work_plan_expanded,
        "Space activates the semantic Work plan button"
    );
    let space = gpui::Keystroke::parse("space").expect("valid Space key");
    test_cx.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    test_cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
    let work_plan_collapsed = test_cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .any(|snapshot| {
                snapshot.label() == Some("Expand work plan")
                    && snapshot.role() == Some(gpui::Role::Button)
                    && snapshot.focused() == Some(true)
            })
    });
    assert!(
        work_plan_collapsed,
        "Space collapses Work plan without losing focus"
    );
    test_cx.update(gpui::Window::focus_next);
    let refresh_again = test_cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .any(|snapshot| {
                snapshot.label() == Some("Refresh")
                    && snapshot.role() == Some(gpui::Role::Button)
                    && snapshot.focused() == Some(true)
            })
    });
    assert!(
        refresh_again,
        "forward traversal returns from Work plan to Refresh"
    );
    let mut composer_reached = false;
    for _ in 0..24 {
        test_cx.update(gpui::Window::focus_next);
        if test_cx.update(|window, _| editor_focus.is_focused(window)) {
            composer_reached = true;
            break;
        }
    }
    assert!(
        composer_reached,
        "Tab traversal from Refresh continues into the seat composer"
    );
    test_cx.simulate_keystrokes("shift-tab");
    let recovery_action_focus = test_cx.update(|window, cx| {
        window
            .focused(cx)
            .expect("Shift+Tab reaches the recovery action above the composer")
    });
    let recovery_control_focused = test_cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .any(|snapshot| {
                snapshot.label() == Some("Refresh provider settings")
                    && snapshot.role() == Some(gpui::Role::Button)
                    && snapshot.focused() == Some(true)
            })
    });
    assert!(
        recovery_control_focused,
        "the recovery action remains a semantic focused button"
    );
    assert_ne!(
        recovery_action_focus, editor_focus,
        "Shift+Tab moves from the draft to the recovery action"
    );

    test_cx.simulate_keystrokes("tab");
    let reverse_editor_focus = test_cx.update(|window, cx| window.focused(cx).unwrap());
    assert_eq!(reverse_editor_focus, editor_focus);
    test_cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value().trim(),
            "hello",
            "Tab navigation never inserts indentation into the inline draft"
        );
    });

    let protected = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    assert_eq!(
        protected.seats[0].delivery.effective_guard,
        DeliveryGuardState::Protected,
        "the rendered takeover request immediately protects delivery"
    );
    let stop_bounds = test_cx
        .debug_bounds("seat-view-stop-run")
        .expect("an active seat run exposes its Stop control");
    test_cx.simulate_click(stop_bounds.center(), Modifiers::default());
    test_cx
        .condition(&view, |_, _| cancelled_streams.load(Ordering::SeqCst) == 1)
        .await;
    assert_eq!(
        cancelled_streams.load(Ordering::SeqCst),
        1,
        "Stop cancels the active provider stream"
    );
    assert!(tokio_runtime.block_on(initial_generate).unwrap().is_err());
    let stopped = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    assert!(matches!(
        stopped.seats[0].current_run,
        ViewAvailability::Available(None)
    ));
    assert!(matches!(
        &stopped.seats[0].current_task,
        ViewAvailability::Available(None)
    ));
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        None,
        "the durable task still exists and this fixture has no pinned input artifact"
    );
    test_cx
        .condition(&view, |view, _| {
            view.control == ControlPresentation::ControlReady
        })
        .await;
    assert!(test_cx.update(|_, cx| view.read(cx).control_action_state().can_take_control));
    view.update_in(test_cx, |view, window, cx| {
        view.set_target(data.clone(), target, stopped.seats[0].clone(), window, cx);
    });
    test_cx.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = test_cx
        .debug_bounds("seat-control-action")
        .expect("a fresh takeover request is available after the run drains");
    test_cx.simulate_click(bounds.center(), Modifiers::default());
    test_cx
        .condition(&view, |view, _| {
            view.control == ControlPresentation::ControlReady
        })
        .await;
    test_cx.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = test_cx
        .debug_bounds("seat-control-action")
        .expect("the drained seat requests explicit takeover confirmation");
    test_cx.simulate_click(bounds.center(), Modifiers::default());
    test_cx
        .condition(&view, |view, _| {
            view.control == ControlPresentation::YouHaveControl
        })
        .await;

    let controlled = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    assert_eq!(
        controlled.seats[0].delivery.effective_guard,
        DeliveryGuardState::Protected
    );
    let ViewAvailability::Available(control_revision) =
        controlled.seats[0].delivery.control_revision
    else {
        panic!("control lease persists a control revision");
    };
    let held_record = match tokio_runtime
        .block_on(runtime.deliver_seat_message(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery,
            project,
            seat: seat_id,
            expected_generation: None,
            expected_control_revision: control_revision,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "send after handback".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: hull_core::RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                route: RouteId::from("seat-takeover-test-route"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                    ContentHash::sha256(b"seat takeover fixture route"),
                ),
                max_output_tokens: Some(32),
            },
        }))
        .unwrap()
    {
        SeatMessageDelivery::Held { record, .. } => record,
        SeatMessageDelivery::Submitted { .. } => {
            panic!("message sent while the user controls the seat must be held")
        }
        SeatMessageDelivery::Queued { .. } => {
            panic!("message sent while the user controls the seat must not be queued")
        }
    };
    assert_eq!(held_record.id, delivery);
    assert_eq!(held_record.reason, HeldDeliveryReason::DeliveryPaused);
    assert_eq!(held_record.disposition, HeldDeliveryDisposition::Held);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    let submit_command = CommandId::new();
    let submit = SubmitHeldDeliveryInput {
        command_id: submit_command,
        delivery: held_record.id,
        seat: seat_id,
        expected_delivery_revision: held_record.revision,
        expected_generation: None,
        expected_control_revision: control_revision,
        actor: Actor::User,
        run: hull_core::RunId::new(),
        attempt: AttemptId::new(),
        task,
        scope: Scope::new(project, None, None).unwrap(),
        route: RouteId::from("seat-takeover-test-route"),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/takeover.toml").unwrap(),
            ContentHash::sha256(b"seat takeover fixture route"),
        ),
        max_output_tokens: Some(32),
    };
    assert!(matches!(
        tokio_runtime.block_on(runtime.submit_held_delivery(submit.clone())),
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::ControlBlocked
        ))
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        store
            .held_delivery(project, seat_id, delivery)
            .unwrap()
            .disposition,
        HeldDeliveryDisposition::Held
    ));

    test_cx.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = test_cx
        .debug_bounds("seat-control-action")
        .expect("Hand back action is rendered");
    test_cx.simulate_click(bounds.center(), Modifiers::default());
    test_cx
        .condition(&view, |view, _| {
            view.control == ControlPresentation::Observing
        })
        .await;
    let after_handback = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    let ViewAvailability::Available(released_control_revision) =
        after_handback.seats[0].delivery.control_revision
    else {
        panic!("handback persists a control revision");
    };
    let released_submit = SubmitHeldDeliveryInput {
        expected_control_revision: released_control_revision,
        ..submit.clone()
    };
    let receipt = tokio_runtime
        .block_on(runtime.submit_held_delivery(released_submit.clone()))
        .unwrap();
    assert_eq!(receipt.command_id, submit_command);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        tokio_runtime
            .block_on(runtime.submit_held_delivery(released_submit.clone()))
            .unwrap(),
        receipt,
        "replaying the same held message returns its original receipt"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        store.held_delivery(project, seat_id, delivery).unwrap().disposition,
        HeldDeliveryDisposition::Submitted { new_command, .. } if new_command == submit_command
    ));

    tokio_runtime
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(view);
    drop(runtime);
    drop(store);
}
