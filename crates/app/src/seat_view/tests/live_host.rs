use super::*;
use hull_core::{CommandId, ContentBlock, Message, MessageId, Role, SeatId};
use hull_runtime::{
    DeliverSeatMessageInput, SeatMessageDelivery, SeatMessageExecution,
    testing::{ScriptedProvider, text_turn},
};
use std::time::Duration;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a provider failure and an explicit retry on the mounted composer"
)]
async fn provider_failure_keeps_draft_visible_until_explicit_send(
    test_cx: &mut gpui::TestAppContext,
) {
    use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        vec![Err(ProviderError::HttpResponse {
            status: 500,
            message: None,
            source: Box::new(ProviderError::InvalidRequest),
        })],
        text_turn("retry succeeded"),
    ]));
    let route = RouteId::from("host-route");
    let provider_id = ProviderId::from("scripted");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let settings = HostProviderRouteSettings {
        default_route: Some(route.clone()),
        route_source: Some(SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        )),
        request_defaults: vec![],
        configured_routes: vec![route.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route,
            provider_id: "scripted".into(),
            model: "model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            authentication_configured: true,
        }],
    };
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .unwrap();
    std::fs::write(directory.path().join("provider-routes.json"), r#"{"default_route":"host-route","routes":[{"id":"host-route","provider_id":"scripted","provider":"chat_completions","endpoint":"https://example.invalid","model":"model"}]}"#).unwrap();
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
        directory.path().to_owned(),
    )
    .host_data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data,
            target,
            None,
            directory.path().join("preferences.json"),
            window,
            cx,
        )
    });
    window
        .condition(&view, |view, _| {
            matches!(view.current_run, ViewAvailability::Available(None))
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("try this request");
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "try this request"));
    window.update(|_, cx| view.update(cx, |view, cx| view.send_message(cx)));
    window
        .condition(&view, |view, _| {
            view.composer_error
                .as_ref()
                .is_some_and(|error| error.contains("Couldn't get a reply"))
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "try this request");
        assert!(!view.composer_sending);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Status)
                        && snapshot
                            .label()
                            .is_some_and(|label| label.contains("Couldn't get a reply"))
                })
        );
    });
    assert_eq!(
        provider.request_count(),
        1,
        "failure must not resubmit the draft"
    );
    window
        .condition(&view, |view, _| {
            matches!(view.current_run, ViewAvailability::Available(None))
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let focus = view.read(cx).composer.read(cx).focus_handles().send.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        let composer = view.read(cx).composer.read(cx);
        assert!(composer.focus_handles().retry.is_focused(window));
    });
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| {
            provider.request_count() == 2 && view.editor.read(cx).value().is_empty()
        })
        .await;
    window.update(|_, cx| assert!(view.read(cx).composer_error.is_none()));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises external admission and completion on the same mounted host view"
)]
async fn hidden_idle_hull_wakes_for_work_and_releases_again_without_losing_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.set_global(crate::idle_preferences::IdlePreferences {
        after: Duration::from_secs(60),
        error: None,
    });
    let clock = test_cx.executor();
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("automatic reply")])
            .with_gate(started.clone(), release.clone()),
    );
    let route = RouteId::from("host-route");
    let provider_id = ProviderId::from("scripted");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    assert!(
        executor
            .block_on(runtime.list_projects(0, 10))
            .unwrap()
            .projects
            .is_empty()
    );
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
        directory.path().to_owned(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let preferences = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            None,
            preferences.clone(),
            window,
            cx,
        )
    });
    window.simulate_input("unsent draft");
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            None,
            target.seat,
        )
        .unwrap()
        .as_deref(),
        Some("unsent draft")
    );
    window.update(|_, cx| view.update(cx, |view, cx| view.set_active(false, cx)));
    window
        .condition(&view, |view, _| view.idle_task.is_some())
        .await;
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(59));
    window.run_until_parked();
    window.update(|_, cx| assert!(!view.read(cx).idle_released));
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|_, cx| assert!(view.read(cx).idle_released));
    let run = RunId::new();
    let sending_runtime = runtime.clone();
    let send = executor.spawn(async move {
        sending_runtime
            .send_to_seat(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: SeatId::HULL_LEAD,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "external message".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route,
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("route.toml").unwrap(),
                        ContentHash::sha256(b"route"),
                    ),
                    max_output_tokens: None,
                },
            })
            .await
    });
    window
        .condition(&view, |view, _| view.stream_run == Some(run))
        .await;
    clock.advance_clock(Duration::from_secs(120));
    window.run_until_parked();
    window.update(|_, cx| assert!(!view.read(cx).idle_released));
    executor
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), started.notified()).await })
        .unwrap();
    release.notify_one();
    window
        .condition(&view, |view, _| {
            view.has_unread() && view.stream_run.is_none()
        })
        .await;
    assert!(matches!(
        executor.block_on(async { tokio::time::timeout(Duration::from_secs(5), send).await }).unwrap().unwrap().unwrap(),
        SeatMessageDelivery::Submitted { run: completed } if completed == run
    ));
    assert_eq!(
        executor
            .block_on(runtime.run_record(None, run))
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
    window
        .condition(&view, |view, _| view.idle_task.is_some())
        .await;
    window.update(|_, cx| {
        cx.update_global::<crate::idle_preferences::IdlePreferences, _>(|preferences, _| {
            preferences.after = Duration::from_secs(15);
        });
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(15));
    window.run_until_parked();
    window.update(|_, cx| assert!(view.read(cx).idle_released));
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "unsent draft");
            assert!(view.has_unread());
            view.set_active(true, cx);
            assert!(!view.idle_released);
            assert!(!view.has_unread());
            assert_eq!(view.editor.read(cx).value(), "unsent draft");
        });
    });
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            None,
            target.seat,
        )
        .unwrap()
        .as_deref(),
        Some("unsent draft")
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
