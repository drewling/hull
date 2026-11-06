use super::*;

#[tokio::test]
async fn completed_worker_reply_is_held_for_the_designated_lead() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let worker = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, worker).await;
    let designation = runtime.ensure_default_project_lead(project).await.unwrap();
    let lead = designation.designation.seat.unwrap();
    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                lead,
                None,
                0,
                hull_core::DeliveryPolicy::Paused,
            )
        })
        .await
        .unwrap();

    let route = RouteId::from("scripted-route");
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"helper reply route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.clone()),
            route_source: Some(route_source.clone()),
            configured_routes: vec![route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    crate::generation_finalization::queue_worker_reply_for_lead(
        &runtime,
        project,
        worker,
        route,
        route_source,
        "The requested work is complete.".into(),
    )
    .await
    .unwrap();

    let record = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let page = runtime
                .held_delivery_page(project, lead, None, 10)
                .await
                .unwrap();
            if let Some(record) = page.records.into_iter().next() {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the Lead receives a held reply");
    assert_eq!(record.seat, lead);
    let artifact = root
        .path()
        .join("artifacts")
        .join(record.payload.path.as_str());
    let message: Message = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    assert_eq!(message.role(), Role::User);
    assert!(matches!(
        message.content(),
        [ContentBlock::Text { text }]
            if text == "Reply from fixture seat:\n\nThe requested work is complete."
    ));
}

#[tokio::test]
async fn seat_message_uses_the_saved_route_instead_of_the_host_default() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let default_route = RouteId::from("scripted-route");
    let selected_route = RouteId::from("route-b");
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    let mut route_b = runtime
        .inner
        .route_registry
        .read()
        .unwrap()
        .routes
        .get(&default_route)
        .unwrap()
        .clone();
    route_b.id = selected_route.clone();
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .insert(selected_route.clone(), route_b);
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(default_route.clone()),
            route_source: Some(source.clone()),
            configured_routes: vec![default_route.clone(), selected_route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            0,
            SeatModelTarget::Explicit(SeatModelRoute::new("route-b", source.clone()).unwrap()),
        )
        .await
        .unwrap();

    let run = RunId::new();
    let attempt = AttemptId::new();
    runtime
        .deliver_seat_message_with_seat_model_selection(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery: HeldDeliveryId::new(),
            project,
            seat,
            expected_generation: None,
            expected_control_revision: 0,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Use the selected seat model".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run,
                attempt,
                task,
                scope: Scope::new(project, None, None).unwrap(),
                route: default_route,
                route_source: source,
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();

    let snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
        .await
        .unwrap();
    let admitted_attempt = snapshot.latest_attempt.unwrap();
    assert_eq!(admitted_attempt.route.route, "route-b");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn active_turn_messages_start_in_fifo_order_after_the_turn_finishes() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let first_started = Arc::new(Notify::new());
    let first_release = Arc::new(Notify::new());
    let (route, provider) = test_route_and_provider(
        Arc::new(GatedProvider {
            started: first_started.clone(),
            release: first_release.clone(),
        }),
        false,
    );
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route.clone()],
        vec![provider],
    )
    .unwrap();
    create_project_and_task(&runtime, project, seat, task).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.id.clone()),
            route_source: Some(source.clone()),
            configured_routes: vec![route.id.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let active_run = RunId::new();
    let active_runtime = runtime.clone();
    let active_turn = tokio::spawn(async move {
        active_runtime
            .generate_with_seat_model_selection(
                CommandId::new(),
                active_run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "active turn".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), first_started.notified())
        .await
        .expect("active provider turn should start");

    let send = |text: &'static str| DeliverSeatMessageInput {
        command_id: CommandId::new(),
        delivery: HeldDeliveryId::new(),
        project,
        seat,
        expected_generation: None,
        expected_control_revision: 0,
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: text.into() }],
        ),
        execution: SeatMessageExecution {
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            route: route.id.clone(),
            route_source: source.clone(),
            max_output_tokens: None,
        },
    };
    let queued_first = runtime
        .deliver_seat_message_with_seat_model_selection(send("queued first"))
        .await
        .unwrap();
    let queued_second = runtime
        .deliver_seat_message_with_seat_model_selection(send("queued second"))
        .await
        .unwrap();
    let SeatMessageDelivery::Queued {
        started: mut first_start,
        completion: first_completion,
        ..
    } = queued_first
    else {
        panic!("a message sent during an active turn should queue");
    };
    let SeatMessageDelivery::Queued {
        started: mut second_start,
        completion: second_completion,
        ..
    } = queued_second
    else {
        panic!("a second message should join the existing FIFO");
    };
    assert!(matches!(
        first_start.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));

    first_release.notify_one();
    active_turn.await.unwrap().unwrap();
    let first_admitted = tokio::time::timeout(Duration::from_secs(5), &mut first_start)
        .await
        .expect("first queued message should be admitted")
        .unwrap()
        .unwrap();
    assert!(matches!(first_admitted, QueuedSeatMessageStart::Started(_)));
    tokio::time::timeout(Duration::from_secs(5), first_started.notified())
        .await
        .expect("first queued provider turn should start");
    first_release.notify_one();
    first_completion.await.unwrap().unwrap();

    let second_admitted = tokio::time::timeout(Duration::from_secs(5), &mut second_start)
        .await
        .expect("second queued message should follow the first")
        .unwrap()
        .unwrap();
    assert!(matches!(
        second_admitted,
        QueuedSeatMessageStart::Started(_)
    ));
    tokio::time::timeout(Duration::from_secs(5), first_started.notified())
        .await
        .expect("second queued provider turn should start");
    first_release.notify_one();
    second_completion.await.unwrap().unwrap();
}

#[tokio::test]
async fn seat_model_change_replay_returns_original_receipt_after_route_disappears() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let command = CommandId::new();
    let target = SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", source).unwrap());
    let original = runtime
        .request_seat_model_change(command, project, seat, 0, target.clone())
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
        .unwrap();

    let replay = runtime
        .request_seat_model_change(command, project, seat, 0, target.clone())
        .await
        .unwrap();
    assert_eq!(replay, original);
    assert!(matches!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .current_route,
        SeatModelRouteStatus::Unavailable { .. }
    ));

    let conflict = runtime
        .request_seat_model_change(command, project, seat, 0, SeatModelTarget::HostDefault)
        .await;
    assert!(matches!(
        conflict,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
}

#[tokio::test]
async fn unavailable_host_default_rejects_before_generation_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
        .unwrap();

    let result = runtime
        .generate_with_seat_model_selection(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Use the selected route".into(),
                }],
            )],
            Some(32),
            None,
        )
        .await;

    assert!(matches!(
        result,
        Err(RuntimeError::SeatModelRouteUnavailable)
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(snapshot.runs, Vec::<hull_store::RunRecord>::new());
    let selection = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(selection.selection.revision, 0);
    assert_eq!(selection.selection.current, SeatModelTarget::HostDefault);
    assert_eq!(selection.selection.pending, None);
}

#[tokio::test]
async fn unconfigured_seat_route_is_rejected_without_replacing_current_selection() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let selected =
        SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", source.clone()).unwrap());
    let applied = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, selected.clone())
        .await
        .unwrap();
    let missing_route =
        SeatModelTarget::Explicit(SeatModelRoute::new("removed-route", source).unwrap());
    let rejected = runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            applied.selection.revision,
            missing_route,
        )
        .await;

    assert!(matches!(
        rejected,
        Err(RuntimeError::SeatModelRouteUnavailable)
    ));
    let after = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(after.selection.revision, applied.selection.revision);
    assert_eq!(after.selection.current, selected);
    assert_eq!(after.selection.pending, None);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn pending_route_changes_apply_last_target_after_the_admitted_route_finishes() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    let route_a = Route::new(
        RouteId::from("route-a"),
        ProviderId::from("scripted"),
        "https://example.invalid",
        "model-a",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    );
    let route_b = Route::new(
        RouteId::from("route-b"),
        ProviderId::from("scripted"),
        "https://example.invalid",
        "model-b",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    );
    let route_c = Route::new(
        RouteId::from("route-c"),
        ProviderId::from("scripted"),
        "https://example.invalid",
        "model-c",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    );
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route_a, route_b, route_c],
        vec![ProviderRegistration {
            id: ProviderId::from("scripted"),
            name: "scripted".to_owned(),
            adapter: Arc::new(GatedProvider {
                started: started.clone(),
                release: release.clone(),
            }),
        }],
    )
    .unwrap();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("route-a")),
            route_source: Some(source.clone()),
            configured_routes: vec![
                RouteId::from("route-a"),
                RouteId::from("route-b"),
                RouteId::from("route-c"),
            ],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let generation_runtime = runtime.clone();
    let generation = tokio::spawn(async move {
        generation_runtime
            .generate_with_seat_model_selection(
                CommandId::new(),
                run,
                attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Use the selected route".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("provider turn should start");

    let route_b_target =
        SeatModelTarget::Explicit(SeatModelRoute::new("route-b", source.clone()).unwrap());
    let first_change = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, route_b_target)
        .await
        .unwrap();
    assert_eq!(
        first_change.selection.outcome,
        Some(SeatModelSelectionOutcome::Pending)
    );
    let route_c_target =
        SeatModelTarget::Explicit(SeatModelRoute::new("route-c", source.clone()).unwrap());
    let second_change = runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            first_change.selection.revision,
            route_c_target.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        second_change.selection.outcome,
        Some(SeatModelSelectionOutcome::Superseded)
    );
    assert_eq!(
        second_change.selection.pending,
        Some(route_c_target.clone())
    );

    release.notify_one();
    generation.await.unwrap().unwrap();

    let selection_after_release = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(
        selection_after_release.selection.current,
        SeatModelTarget::HostDefault
    );
    assert_eq!(
        selection_after_release.selection.pending,
        Some(route_c_target.clone())
    );
    assert_eq!(
        selection_after_release.selection.outcome,
        Some(SeatModelSelectionOutcome::Superseded)
    );
    assert!(matches!(
        selection_after_release.current_route,
        SeatModelRouteStatus::Configured { ref route_id, ref model, .. }
            if route_id.as_str() == "route-a" && model == "model-a"
    ));

    let attempt_snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
        .await
        .unwrap();
    let admitted_attempt = attempt_snapshot.latest_attempt.unwrap();
    assert_eq!(admitted_attempt.route.route, "route-a");
    assert_eq!(admitted_attempt.route.source_revision, source.clone());

    let next_run = RunId::new();
    let next_attempt = AttemptId::new();
    let next_runtime = runtime.clone();
    let next_generation = tokio::spawn(async move {
        next_runtime
            .generate_with_seat_model_selection(
                CommandId::new(),
                next_run,
                next_attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Use the newly selected route".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the next fresh admission should start on the selected route");
    let applied_selection = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(
        applied_selection.selection.current,
        SeatModelTarget::Explicit(SeatModelRoute::new("route-c", source.clone()).unwrap())
    );
    assert_eq!(applied_selection.selection.pending, None);
    assert_eq!(
        applied_selection.selection.outcome,
        Some(SeatModelSelectionOutcome::Applied)
    );
    assert!(matches!(
        applied_selection.current_route,
        SeatModelRouteStatus::Configured { ref route_id, ref model, .. }
            if route_id.as_str() == "route-c" && model == "model-c"
    ));
    let next_snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, next_run, next_attempt))
        .await
        .unwrap();
    let next_admitted_attempt = next_snapshot.latest_attempt.unwrap();
    assert_eq!(next_admitted_attempt.route.route, "route-c");
    assert_eq!(next_admitted_attempt.route.source_revision, source);
    release.notify_one();
    next_generation.await.unwrap().unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn failed_pending_route_preserves_current_route_for_the_next_generation() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(GatedProvider {
            started: started.clone(),
            release: release.clone(),
        }),
    );
    create_project_and_task(&runtime, project, seat, task).await;

    let initial_source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    let mut pending_route = runtime
        .inner
        .route_registry
        .read()
        .unwrap()
        .routes
        .get(&RouteId::from("scripted-route"))
        .unwrap()
        .clone();
    pending_route.id = RouteId::from("route-b");
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .insert(RouteId::from("route-b"), pending_route);
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(initial_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route"), RouteId::from("route-b")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let active_run = RunId::new();
    let active_attempt = AttemptId::new();
    let active_runtime = runtime.clone();
    let active_generation = tokio::spawn(async move {
        active_runtime
            .generate_with_seat_model_selection(
                CommandId::new(),
                active_run,
                active_attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Hold the active turn".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the active generation should start");

    let pending_target =
        SeatModelTarget::Explicit(SeatModelRoute::new("route-b", initial_source).unwrap());
    let pending = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, pending_target.clone())
        .await
        .unwrap();
    assert_eq!(
        pending.selection.outcome,
        Some(SeatModelSelectionOutcome::Pending)
    );
    let current_source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v2"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(current_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let busy_selection = runtime
        .generate_with_seat_model_selection(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "The active turn must keep the pending intent".into(),
                }],
            )],
            Some(32),
            None,
        )
        .await;
    assert!(matches!(
        busy_selection,
        Err(RuntimeError::SeatModelRouteUnavailable)
    ));
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .outcome,
        Some(SeatModelSelectionOutcome::Pending)
    );

    release.notify_one();
    active_generation.await.unwrap().unwrap();
    let unavailable = runtime
        .generate_with_seat_model_selection(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Reject the unavailable pending route".into(),
                }],
            )],
            Some(32),
            None,
        )
        .await;
    assert!(matches!(
        unavailable,
        Err(RuntimeError::SeatModelRouteUnavailable)
    ));
    let failed = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(failed.selection.current, SeatModelTarget::HostDefault);
    assert_eq!(failed.selection.pending, Some(pending_target));
    assert_eq!(
        failed.selection.outcome,
        Some(SeatModelSelectionOutcome::Failed)
    );

    let next_run = RunId::new();
    let next_attempt = AttemptId::new();
    let next_runtime = runtime.clone();
    let next_generation = tokio::spawn(async move {
        next_runtime
            .generate_with_seat_model_selection(
                CommandId::new(),
                next_run,
                next_attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Use the current route after the failed pending request".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the next admission should use the current route");
    let snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, next_run, next_attempt))
        .await
        .unwrap();
    let admitted_attempt = snapshot.latest_attempt.unwrap();
    assert_eq!(admitted_attempt.route.route, "scripted-route");
    assert_eq!(admitted_attempt.route.source_revision, current_source);
    release.notify_one();
    next_generation.await.unwrap().unwrap();
}
