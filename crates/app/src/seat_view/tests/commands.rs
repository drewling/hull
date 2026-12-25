use super::*;
use crate::runtime_data::RuntimeProjectData;

struct ReleaseProvider(Arc<Notify>);

impl Drop for ReleaseProvider {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

#[gpui::test]
async fn project_command_failure_keeps_draft_then_user_can_send_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(commands.join("review.md"), "Review $1").unwrap();
    let provider_started = Arc::new(Notify::new());
    let provider_release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("completed")])
            .with_gate(provider_started.clone(), provider_release.clone()),
    );
    let route = RouteId::from("fixture");
    let provider_id = ProviderId::from("fixture");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_with_providers(
            root.path(),
            vec![Route::new(
                route.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "model",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "fixture".into(),
                adapter: provider.clone(),
            }],
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: vec![route.clone()],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                enabled: true,
                id: route,
                provider_id: "fixture".into(),
                credential_route: None,
                model: "model".into(),
                provider_name: "fixture",
                oauth_provider: None,
                supports_effort: false,
                allows_keyless: true,
                has_credential_metadata: false,
            }],
            ..Default::default()
        })
        .unwrap();
    let release_guard = ReleaseProvider(provider_release.clone());
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Project".into(), root.path().to_owned()))
        .unwrap();
    executor
        .block_on(runtime.register_host_project_context(root.path(), project))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Builder".into(), "worker".into()))
        .unwrap();
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .pop()
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Project",
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) = super::add_rooted_seat(test_cx, move |window, cx| {
        SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap()
    });
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view
                    .model_picker
                    .as_ref()
                    .is_some_and(|picker| picker.read(cx).selected_route_ready())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("/review 'unclosed");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window.debug_bounds("seat-chat.send").expect("send control");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |view, _| view.composer_error.is_some())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.composer_error.as_deref(),
            Some("Command arguments could not be read. Check the quoting and required arguments.")
        );
        assert_eq!(view.editor.read(cx).value(), "/review 'unclosed");
    });
    settle_toasts(window);
    assert!(
        window
            .debug_bounds("hull-toast-message")
            .expect("composer error toast")
            .size
            .height
            > gpui::px(18.),
        "an error without a transcript row must show its complete reason"
    );
    assert_eq!(provider.request_count(), 0);
    assert_eq!(
        executor
            .block_on(runtime.project_work_page(project, None, 1))
            .unwrap()
            .total_count,
        0
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.replace_all("/review changes", window, cx);
            });
            view.focus_composer(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let send = window.debug_bounds("seat-chat.send").expect("send control");
    window.simulate_click(send.center(), Modifiers::default());
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(provider_started.notified()), Box::pin(timeout))
                .await,
            futures_util::future::Either::Left(((), _))
        ),
        "the user-corrected send reaches the provider"
    );
    assert_eq!(provider.request_count(), 1);
    let messages = provider.requests(|requests| requests[0].messages.clone());
    let texts = messages
        .iter()
        .flat_map(hull_core::Message::content)
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        texts
            .iter()
            .filter(|text| text.contains("<hull-command name=\"/review\""))
            .count(),
        1
    );
    assert!(texts.iter().any(|text| text.contains("Review changes")));
    assert!(texts.contains(&"/review changes"));
    drop(release_guard);
    window
        .condition(&view, |view, cx| {
            !view.composer_sending && view.editor.read(cx).value().is_empty()
        })
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn a_skill_is_suggested_at_the_cursor_anywhere_in_the_message(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    for name in ["audit-fixture", "tidy-fixture"] {
        let skill = root.path().join(".agents/skills").join(name);
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Fixture skill.\n---\nbody"),
        )
        .unwrap();
    }
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_with_providers(root.path(), vec![], vec![]))
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Project".into(), root.path().to_owned()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Builder".into(), "worker".into()))
        .unwrap();
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .pop()
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Project",
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) = super::add_rooted_seat(test_cx, move |window, cx| {
        SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });

    for (typed, expected) in [
        ("please /audit-fix", "please /audit-fixture "),
        (
            "then /tidy-fix",
            "please /audit-fixture then /tidy-fixture ",
        ),
    ] {
        window.simulate_input(typed);
        window
            .condition(&view, |view, _| view.command_registry.is_some())
            .await;
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("enter");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), expected));
    }
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).tokens().len(), 2);
    });

    // Commands run only from the start of a message, so none is offered later in one.
    window.simulate_input("/compact");
    window
        .condition(&view, |view, _| view.command_registry.is_some())
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.render_command_suggestions(window, cx).is_none());
            assert!(!view.handle_command_suggestion_action(
                super::super::command_suggestions::CommandSuggestionKeyAction::Enter {
                    secondary: false,
                    shift: false,
                },
                window,
                cx,
            ));
        });
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::CancelActive))
        .unwrap();
}
