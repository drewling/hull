use crate::{settings_view::SettingsView, test_wait::RealCondition as _};
use gpui::{
    AppContext, Focusable, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext,
    px,
};
use hull_runtime::{ProviderRouteCredentialMode, ProviderRouteSetupKind};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

#[gpui::test]
async fn keyless_catalog_http_failures_offer_retry_only_for_missing_endpoint(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    for (status, denial) in [(401, true), (404, false)] {
        let (root, runtime, executor, project_data) =
            crate::runtime_data::test_support::local_project_fixture();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0, "request ended before headers");
                request.extend_from_slice(&chunk[..count]);
            }
            assert!(request.starts_with(b"GET /v1/models "));
            write!(
                socket,
                "HTTP/1.1 {status} Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let config = serde_json::json!({"default_route":"a","routes":[
            {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
        ]});
        std::fs::write(
            hull_runtime::host_provider_routes_path(root.path()),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        runtime.refresh_host_provider_routes(root.path()).unwrap();
        let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
            runtime,
            executor.handle().clone(),
            project_data.project(),
            "Test project",
            root.path().to_path_buf(),
        );
        let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
        wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
            view.provider_profiles.route_management.is_loaded()
        })
        .await;
        window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
        click_label(&mut window, "Manage OpenAI-compatible 1 models");
        crate::notification_test_support::wait_for_rendered_view(
            &mut window,
            Duration::from_secs(3),
            |items| {
                items.iter().any(|item| {
                    item.label().is_some_and(|label| {
                        if denial {
                            label.contains("The provider denied access.")
                        } else {
                            label.contains("Couldn’t load models.")
                        }
                    })
                })
            },
        )
        .await;
        let labels = rendered_labels(&mut window);
        assert_eq!(
            labels.iter().any(|label| label == "Retry model discovery"),
            !denial,
            "HTTP {status}"
        );
        server.join().unwrap();
    }
}

#[gpui::test]
async fn configured_openrouter_route_is_visible_without_duplicate_subscription_rows(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("temporary host data directory");
    hull_runtime::initialize_host_provider_routes(root.path()).expect("default routes initialize");
    append_openrouter_route(root.path());
    hull_runtime::load_host_provider_routes(root.path()).expect("OpenRouter test route is valid");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_owned())
        .expect("scratch host runtime starts");
    let data = host.data();
    let (settings, mut window) = open_provider_settings(test_cx, data);

    wait_for_route_management_state(
        &mut window,
        &settings,
        "initial route snapshot settles",
        |view| !view.provider_profiles.route_management.is_loading(),
    )
    .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.update(|_, cx| {
            settings.update(cx, |view, _| {
                view.provider_profiles.route_management.is_loaded()
            })
        }),
        "route snapshot loads successfully"
    );

    let route = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            view.provider_profiles
                .route_management
                .routes()
                .and_then(|routes| {
                    routes
                        .iter()
                        .find(|route| route.provider_name == "OpenRouter")
                })
                .cloned()
                .expect("configured OpenRouter route is listed")
        })
    });
    assert_eq!(route.display_name, "OpenRouter 1");
    assert_eq!(route.credential_mode, ProviderRouteCredentialMode::ApiKey);
    let labels = rendered_labels(&mut window);
    assert!(labels.iter().any(|label| label.contains("OpenRouter 1;")));
    assert!(
        !labels
            .iter()
            .any(|label| label.contains("Subscription route"))
    );

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn profile_load_failure_uses_shared_toast_and_read_only_retry(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    let clock = test_cx.executor();
    test_cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (settings, mut window) = open_provider_settings(test_cx, project_data.host_data());
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load provider profiles."))
        },
    )
    .await;
    wait_for_route_management_state(&mut window, &settings, "route snapshot settles", |view| {
        !view.provider_profiles.route_management.is_loading()
    })
    .await;
    let first = window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.provider_profiles.route_management.snapshot = None;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Configured providers could not be loaded."))
        );
        settings
            .read(cx)
            .provider_profiles
            .load_error
            .clone()
            .unwrap()
    });
    click_label(&mut window, "Dismiss");
    window
        .real_condition(&settings, "profile failure dismissed", |view, _| {
            view.provider_profiles.load_error_dismissed
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load provider profiles."))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Configured providers could not be loaded."))
        );
    });
    clock.advance_clock(Duration::from_millis(300));
    window.run_until_parked();
    assert_eq!(
        rendered_labels(&mut window)
            .iter()
            .filter(|label| *label == "Retry")
            .count(),
        1,
        "only the post-dismiss Retry remains after the toast exits"
    );
    click_label(&mut window, "Retry");
    window
        .real_condition(&settings, "profile read retried", |view, _| {
            view.provider_profiles
                .load_error
                .as_ref()
                .is_some_and(|current| !std::rc::Rc::ptr_eq(current, &first))
        })
        .await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn route_snapshot_failure_keeps_independent_read_only_retry(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.enter(cx);
            view.provider_profiles.route_management.snapshot = None;
            view.provider_profiles.route_management.loading = false;
            cx.notify();
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Configured providers could not be loaded."))
        );
    });
    click_label(&mut window, "Retry");
    wait_for_route_management_state(&mut window, &settings, "snapshot retry completes", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn claude_code_paste_row_appears_only_while_sign_in_waits_and_submits_by_keyboard(
    test_cx: &mut TestAppContext,
) {
    use hull_runtime::auth::AuthProvider;
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let submit = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Submit sign-in code"))
        })
    };
    // A real sign-in would open the browser, so mark the row busy the way `start_action` does.
    let mut set_busy = |window: &mut VisualTestContext, provider| {
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.enter(cx);
                let profiles = &mut view.provider_profiles;
                for row in &mut profiles.rows {
                    row.busy = row.option.provider == provider;
                    if row.busy {
                        profiles
                            .active_actions
                            .insert(row.option.route_id.as_str().to_owned());
                    }
                }
                cx.notify();
            })
        });
    };
    set_busy(&mut window, AuthProvider::OpenAi);
    assert!(
        submit(&mut window).is_none(),
        "OpenAI sign-in has no code row"
    );
    set_busy(&mut window, AuthProvider::Anthropic);
    let button = submit(&mut window).expect("Claude sign-in shows the code row");
    assert_eq!(button.disabled(), Some(true), "empty field disables Submit");

    let input = window.update(|_, cx| {
        settings
            .read(cx)
            .provider_profiles
            .code_input
            .clone()
            .unwrap()
    });
    window.update(|window, cx| {
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    window.simulate_input("abc#state");
    window.run_until_parked();
    let button = submit(&mut window).expect("code row stays");
    assert_ne!(button.disabled(), Some(true), "typing enables Submit");
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(
            input.read(cx).value().as_ref(),
            "",
            "Enter submits and empties"
        );
    });
    assert_eq!(
        submit(&mut window).and_then(|item| item.disabled()),
        Some(true),
        "Submit disables again after submitting"
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn dismissed_connection_retry_stays_off_page_and_preserves_feedback(
    test_cx: &mut TestAppContext,
) {
    let clock = test_cx.executor();
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let provider = hull_runtime::auth::AuthProvider::Anthropic;
    let route = window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.enter(cx);
            let row = view
                .provider_profiles
                .rows
                .iter_mut()
                .find(|row| row.option.provider == provider)
                .expect("Anthropic profile is available");
            let route = row.option.route_id.clone();
            row.feedback = super::super::completion::sign_in_error_completion(
                &hull_runtime::ProviderConnectionError::Authentication(
                    hull_runtime::auth::AuthError::Browser,
                ),
            )
            .feedback;
            super::super::completion::schedule_toasts(cx);
            cx.notify();
            route
        })
    });
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let stale_retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry connecting Anthropic"))
            .unwrap()
            .bounds()
            .center()
    });
    window.update(|_, cx| settings.update(cx, |view, cx| view.leave(cx)));
    window.simulate_click(stale_retry, gpui::Modifiers::default());
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            assert!(
                !view
                    .provider_profiles
                    .rows
                    .iter()
                    .find(|row| row.option.route_id == route)
                    .unwrap()
                    .busy,
                "off-page Retry must not start an operation"
            );
            view.enter(cx);
        })
    });
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    click_label(&mut window, "Dismiss");
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            let row = view
                .provider_profiles
                .rows
                .iter()
                .find(|row| row.option.route_id == route)
                .unwrap();
            assert!(row.feedback_dismissed);
            view.leave(cx);
            view.enter(cx);
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert!(
            window.toasts(cx).is_empty(),
            "dismissed error does not return on re-entry"
        );
        window.draw(cx).clear(cx);
    });
    window.update(|_, cx| {
        let row = settings
            .read(cx)
            .provider_profiles
            .rows
            .iter()
            .find(|row| row.option.route_id == route)
            .unwrap();
        assert!(row.feedback.is_some());
        assert!(row.feedback_dismissed);
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

async fn settings_model_reveal_after_wheel(test_cx: &mut TestAppContext, horizontal: bool) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let routes: Vec<_> = ('a'..='l').map(|suffix| serde_json::json!({
        "id": suffix.to_string(), "provider_id": format!("local-{suffix}"),
        "provider": "chat_completions", "preset": "lmstudio", "model": format!("model-{suffix}")
    })).collect();
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&serde_json::json!({"default_route":"l","routes":routes})).unwrap(),
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    click_label(&mut window, "Model L");
    let (pos, before) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let first = items
            .iter()
            .find(|item| item.label() == Some("Model B"))
            .expect("model B")
            .bounds();
        let pos = items
            .into_iter()
            .find(|item| item.role() == Some(gpui::Role::MenuItemRadio) && item.visible())
            .expect("visible model row")
            .bounds()
            .center();
        (pos, first.top())
    });
    window.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: pos,
        delta: gpui::ScrollDelta::Pixels(if horizontal {
            gpui::point(px(-40.), px(0.))
        } else {
            gpui::point(px(0.), px(-40.))
        }),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let after = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Model B"))
            .expect("model B after wheel")
            .bounds()
            .top();
        assert!(
            after < before,
            "wheel must actually move the model list: {before:?} → {after:?}"
        );
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let final_top = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Model B"))
            .expect("model B after callback")
            .bounds()
            .top();
        assert_eq!(final_top, after, "initial reveal must not undo newer wheel");
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn settings_model_initial_reveal_preserves_vertical_wheel(test_cx: &mut TestAppContext) {
    settings_model_reveal_after_wheel(test_cx, false).await;
}

#[gpui::test]
async fn settings_model_initial_reveal_preserves_horizontal_wheel(test_cx: &mut TestAppContext) {
    settings_model_reveal_after_wheel(test_cx, true).await;
}

#[gpui::test]
async fn default_model_menu_reveals_saved_route_and_dismisses_when_anchor_scrolls_out(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let routes: Vec<_> = ('a'..='l').map(|suffix| serde_json::json!({
        "id": suffix.to_string(), "provider_id": format!("local-{suffix}"),
        "provider": "chat_completions", "preset": "lmstudio", "model": format!("model-{suffix}")
    })).collect();
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&serde_json::json!({"default_route":"l","routes":routes})).unwrap(),
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    click_label(&mut window, "Model L");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let outside = gpui::point(px(740.), px(10.));
    window.simulate_mouse_move(outside, None, gpui::Modifiers::default());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: outside,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(60.))),
        ..Default::default()
    });
    let at_top = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.role() == Some(gpui::Role::MenuItemRadio) && item.visible())
            .expect("visible model row")
            .bounds()
            .center()
    });
    window.simulate_mouse_move(at_top, None, gpui::Modifiers::default());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: at_top,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(60.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let item = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.role() == Some(gpui::Role::MenuItemRadio) && item.label() == Some("Model L")
            })
            .expect("saved row is mounted");
        assert_eq!(item.checked(), Some(true));
        assert!(
            item.visible(),
            "saved row must be visible when menu opens: {:?}",
            item.bounds()
        );
    });
    let trigger_center = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.role() == Some(gpui::Role::Button) && item.label() == Some("Model L"))
            .expect("model trigger before scrolling")
            .bounds()
            .center()
            .y
    });
    // Scroll half the trigger out regardless of the Settings header spacing.
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(px(700.), px(400.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), -trigger_center)),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let trigger = items
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Button) && item.label() == Some("Model L"))
            .expect("model trigger")
            .bounds();
        assert!(
            trigger.top() < px(0.) && trigger.bottom() > px(0.),
            "trigger is partly visible: {trigger:?}"
        );
        assert!(
            items
                .iter()
                .any(|item| item.role() == Some(gpui::Role::MenuItemRadio)),
            "partially visible trigger keeps menu open"
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(px(700.), px(400.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-10000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let trigger = items
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Button) && item.label() == Some("Model L"))
            .expect("model trigger")
            .bounds();
        assert!(
            trigger.bottom() <= px(0.),
            "trigger is outside viewport: {trigger:?}"
        );
        assert!(
            !items
                .iter()
                .any(|item| item.role() == Some(gpui::Role::MenuItemRadio)),
            "menu dismissed after scrolling trigger out"
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(px(700.), px(400.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(10000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let trigger = items
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Button) && item.label() == Some("Model L"))
            .expect("model trigger")
            .bounds();
        assert!(
            trigger.top() >= px(0.),
            "trigger returned to viewport: {trigger:?}"
        );
        assert!(
            !items
                .iter()
                .any(|item| item.role() == Some(gpui::Role::MenuItemRadio)),
            "returning trigger does not reopen the dismissed menu"
        );
    });
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(hull_runtime::host_provider_routes_path(root.path())).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved["default_route"], "l",
        "opening does not save a new default"
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn choosing_a_default_model_saves_it(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(hull_runtime::host_provider_routes_path(root.path()), r#"{"default_route":"a","routes":[{"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","model":"model-a"},{"id":"b","provider_id":"local-b","provider":"chat_completions","preset":"lmstudio","model":"model-b"}]}"#).unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    let mut trigger_focused = false;
    for _ in 0..30 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            trigger_focused = gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Model A") && item.focused() == Some(true));
        });
        if trigger_focused {
            break;
        }
    }
    assert!(trigger_focused, "default trigger is keyboard reachable");
    window.simulate_keystrokes("enter");
    let labels = rendered_labels(&mut window);
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("Search models")),
        "default-model menu offers search: {labels:?}"
    );
    assert!(!labels.iter().any(|label| label == "Manage providers…"));
    let search = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Search models"))
            })
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(search, gpui::Modifiers::default());
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.label() == Some("Model A")
            && item.role() == Some(gpui::Role::MenuItemRadio)
            && item.checked() == Some(true)));
        assert!(snapshots.iter().any(|item| item.label() == Some("Model B")
            && item.role() == Some(gpui::Role::MenuItemRadio)
            && item.checked() == Some(false)));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Search models. Highlighted: Model B"))
        );
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Model A") && item.focused() == Some(true)),
            "Escape restores focus to the default model trigger"
        );
    });
    window.simulate_keystrokes("enter");
    click_label(&mut window, "Search models. Highlighted: Model A");
    window.simulate_input("zzz");
    let labels = rendered_labels(&mut window);
    assert!(labels.iter().any(|label| label == "No models match “zzz”"));
    assert!(labels.iter().any(|label| label == "Clear search"));
    assert!(!labels.iter().any(|label| label == "Manage providers…"));
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("model b");
    let labels = rendered_labels(&mut window);
    assert!(labels.iter().any(|label| label == "Model B"));
    assert_eq!(
        labels
            .iter()
            .filter(|label| label.as_str() == "Model A")
            .count(),
        1,
        "only the unchanged trigger remains: {labels:?}"
    );
    let unchanged: serde_json::Value = serde_json::from_slice(
        &std::fs::read(hull_runtime::host_provider_routes_path(root.path())).unwrap(),
    )
    .unwrap();
    assert_eq!(unchanged["default_route"], "a", "filtering does not save");
    click_label(&mut window, "Model B");
    wait_for_route_management_state(&mut window, &settings, "default model saves", |view| {
        !view.provider_profiles.default_saving
            && view
                .provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .and_then(|settings| settings.default_route)
                .is_some_and(|route| route.as_str() == "b")
            && view
                .provider_profiles
                .route_management
                .routes()
                .is_some_and(|routes| {
                    routes
                        .iter()
                        .any(|route| route.route_id.as_str() == "b" && route.is_default)
                        && routes
                            .iter()
                            .any(|route| route.route_id.as_str() == "a" && !route.is_default)
                })
    })
    .await;
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(hull_runtime::host_provider_routes_path(root.path())).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["default_route"], "b");
    assert_eq!(saved["routes"].as_array().unwrap().len(), 2);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn failed_default_save_keeps_retry_after_toast_expiry(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = hull_runtime::host_provider_routes_path(root.path());
    let config = r#"{"default_route":"a","routes":[{"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","model":"model-a"},{"id":"b","provider_id":"local-b","provider":"chat_completions","preset":"lmstudio","model":"model-b"}]}"#;
    std::fs::write(&path, config).unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    click_label(&mut window, "Model A");
    std::fs::write(&path, b"invalid config").unwrap();
    click_label(&mut window, "Model B");
    wait_for_route_management_state(&mut window, &settings, "default save fails", |view| {
        view.provider_profiles
            .default_retry
            .as_ref()
            .is_some_and(|route| route.as_str() == "b")
    })
    .await;
    let labels = rendered_labels(&mut window);
    assert!(
        labels
            .iter()
            .any(|label| label == "Couldn’t change the default model.")
    );
    assert!(labels.iter().any(|label| label == "Model B"));
    std::fs::write(&path, config).unwrap();
    let clock = test_cx.executor();
    clock.advance_clock(std::time::Duration::from_secs(8));
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(
            settings
                .read(cx)
                .provider_profiles
                .default_retry
                .as_ref()
                .map(|route| route.as_str()),
            Some("b"),
            "expiry leaves the failed route available for explicit retry"
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let mut retries = items.iter().filter(|item| item.label() == Some("Retry"));
        let retry = retries.next().expect("content Retry after expiry");
        assert_eq!(
            retry.path().last(),
            Some(&gpui::ElementId::from(
                "settings-default-model-content-retry"
            ))
        );
        assert!(retries.next().is_none());
    });
    click_label(&mut window, "Retry");
    wait_for_route_management_state(&mut window, &settings, "default retry saves", |view| {
        !view.provider_profiles.default_saving
            && view.provider_profiles.default_retry.is_none()
            && view
                .provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .and_then(|settings| settings.default_route)
                .is_some_and(|route| route.as_str() == "b")
            && view
                .provider_profiles
                .route_management
                .routes()
                .is_some_and(|routes| {
                    routes
                        .iter()
                        .any(|route| route.route_id.as_str() == "b" && route.is_default)
                        && routes
                            .iter()
                            .any(|route| route.route_id.as_str() == "a" && !route.is_default)
                })
    })
    .await;
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["default_route"], "b");
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn tab_reveals_provider_model_save_in_a_short_window(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let long_id =
        "model-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let (endpoint, server) = model_list_server(&[
        r#"{"data":[{"id":"model-a"},{"id":"model-1"},{"id":"model-2"},{"id":"model-3"},{"id":"model-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#,
    ]);
    let long_name = crate::model_display::name(long_id);
    let config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
    ]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    wait_for_route_management_state(&mut window, &settings, "model discovery finishes", |view| {
        view.provider_profiles
            .model_page
            .as_ref()
            .and_then(|route| view.provider_profiles.model_drafts.get(route))
            .is_some_and(|page| !page.loading)
    })
    .await;
    let label = window
        .debug_bounds("provider-model-label-model-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .expect("long model label");
    assert_eq!(label.size.height, px(3. * crate::theme::BODY_LINE_HEIGHT));
    let row = window
        .debug_bounds("provider-model-row-model-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .expect("long model row");
    assert!(label.top() - row.top() >= px(crate::theme::spacing::XS));
    assert!(row.bottom() - label.bottom() >= px(crate::theme::spacing::XS));
    let initial_list = window.debug_bounds("provider-model-list").unwrap();
    let initial_row_offset = row.top() - initial_list.top();
    click_label(&mut window, "Search models");
    let mut found = false;
    let mut focused_model = false;
    let mut toggled_model = false;
    for _ in 0..20 {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let list = window.debug_bounds("provider-model-list").unwrap();
        let row = window.debug_bounds("provider-model-row-model-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
        let result = window.update(|window, cx| {
            let viewport = settings.read(cx).scroll.bounds();
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            focused_model |= snapshots.iter().any(|item| {
                if item.focused() != Some(true) || item.label() != Some(long_name.as_str()) {
                    return false;
                }
                let bounds = item.bounds();
                assert!(
                    bounds.top() >= viewport.top() && bounds.bottom() + px(2.) <= viewport.bottom(),
                    "focused model checkbox {bounds:?} has no focus-ring room inside {viewport:?}"
                );
                assert!(
                    bounds.top() >= list.top() && bounds.bottom() + px(2.) <= list.bottom(),
                    "focused model checkbox {bounds:?} has no focus-ring room inside {list:?}"
                );
                assert!(
                    row.top() - list.top() < initial_row_offset,
                    "inner model list must scroll"
                );
                item.visible() && bounds.right() <= list.right()
            });
            snapshots
                .into_iter()
                .find(|item| item.focused() == Some(true) && item.label() == Some("Save"))
                .map(|item| (viewport, item.bounds()))
        });
        if focused_model && !toggled_model {
            let keystroke = gpui::Keystroke::parse("space").unwrap();
            window.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(gpui::KeyUpEvent { keystroke });
            window.update(|_, cx| {
                let profiles = &settings.read(cx).provider_profiles;
                let page = profiles
                    .model_drafts
                    .get(profiles.model_page.as_ref().unwrap())
                    .unwrap();
                assert!(page.selected.contains(long_id));
            });
            toggled_model = true;
        }
        if let Some((viewport, bounds)) = result {
            assert!(
                focused_model,
                "Tab reaches the enabled model checkbox first"
            );
            assert!(
                bounds.top() >= viewport.top() && bounds.bottom() + px(2.) <= viewport.bottom(),
                "focused Save {bounds:?} has no focus-ring room inside {viewport:?}"
            );
            found = true;
            break;
        }
    }
    assert!(focused_model, "Tab reaches the enabled model checkbox");
    assert!(found, "Tab reveals the focused Save action");
    server.join().unwrap();
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn nested_scroll_reveals_a_focused_control_in_both_viewports(cx: &mut TestAppContext) {
    use gpui::{
        Context, InteractiveElement as _, ParentElement as _, Render,
        StatefulInteractiveElement as _, Styled as _, Window, div,
    };

    struct NestedScroll {
        outer: gpui::ScrollHandle,
        inner: gpui::ScrollHandle,
        focus: gpui::FocusHandle,
    }
    impl Render for NestedScroll {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div()
                .id("outer-scroll")
                .size(px(100.))
                .overflow_y_scroll()
                .track_scroll(&self.outer)
                .reveal_focused_descendant_vertically()
                .child(div().h(px(200.)))
                .child(
                    div()
                        .id("inner-scroll")
                        .h(px(100.))
                        .overflow_y_scroll()
                        .track_scroll(&self.inner)
                        .reveal_focused_descendant_vertically()
                        .child(div().h(px(200.)))
                        .child(
                            div()
                                .id("nested-target")
                                .debug_selector(|| "nested-target".into())
                                .track_focus(&self.focus)
                                .h(px(20.)),
                        ),
                )
                .child(div().h(px(200.)))
        }
    }
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(|_, cx| NestedScroll {
        outer: gpui::ScrollHandle::new(),
        inner: gpui::ScrollHandle::new(),
        focus: cx.focus_handle(),
    });
    window.update(|window, cx| {
        let focus = view.read(cx).focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let target = window.debug_bounds("nested-target").unwrap();
    window.update(|_, cx| {
        let view = view.read(cx);
        let outer = view.outer.bounds();
        let inner = view.inner.bounds();
        assert!(view.outer.offset().y < px(0.) && view.inner.offset().y < px(0.));
        assert!(
            target.top() >= outer.top() && target.bottom() <= outer.bottom(),
            "outer {outer:?}, target {target:?}"
        );
        assert!(
            target.top() >= inner.top() && target.bottom() <= inner.bottom(),
            "inner {inner:?}, target {target:?}"
        );
    });
}

#[gpui::test]
async fn provider_model_page_saves_checkbox_selection_without_deleting_routes(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (endpoint, server) = model_list_server(&[
        r#"{"data":[{"id":"model-haiku-4-5"},{"id":"model-haiku-5-5"},{"id":"model-b"}]}"#,
    ]);
    let config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-haiku-5-5"},
        {"id":"b","provider_id":"local-b","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"credential_route":"a","model":"model-b"},
        {"id":"older","provider_id":"local-older","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"credential_route":"a","model":"model-haiku-4-5"}
    ]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    wait_for_route_management_state(&mut window, &settings, "model discovery finishes", |view| {
        view.provider_profiles
            .model_page
            .as_ref()
            .and_then(|route| view.provider_profiles.model_drafts.get(route))
            .is_some_and(|page| !page.loading)
    })
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let older = snapshots
            .iter()
            .find(|row| row.label() == Some("Model Haiku 4.5") && row.checked().is_some())
            .expect("Settings retains the older model checkbox alongside the latest model");
        assert!(older.visible(), "the older model checkbox is visible");
        assert_eq!(older.checked(), Some(true), "the older model stays checked");
        assert_ne!(
            older.disabled(),
            Some(true),
            "the older model is not locked"
        );
        assert!(snapshots.iter().any(|row| {
            row.visible() && row.label() == Some("Model Haiku 5.5") && row.checked() == Some(true)
        }));
    });
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Model Haiku 5.5");
    click_label(&mut window, "Model B");
    wait_for_route_management_state(&mut window, &settings, "new default saves", |view| {
        !view.provider_profiles.default_saving
            && view
                .provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .and_then(|settings| settings.default_route)
                .is_some_and(|route| route.as_str() == "b")
    })
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Model Haiku 5.5");
    click_label(&mut window, "Save");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "old default can be deselected",
        |view| {
            view.provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .is_some_and(|settings| {
                    settings
                        .route_summaries
                        .iter()
                        .any(|route| route.id.as_str() == "a" && !route.enabled)
                })
        },
    )
    .await;
    click_label(&mut window, "Model Haiku 5.5");
    click_label(&mut window, "Save");
    wait_for_route_management_state(&mut window, &settings, "old default is reenabled", |view| {
        view.provider_profiles
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok())
            .is_some_and(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .any(|route| route.id.as_str() == "a" && route.enabled)
            })
    })
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Model B");
    click_label(&mut window, "Model Haiku 5.5");
    wait_for_route_management_state(&mut window, &settings, "original default saves", |view| {
        !view.provider_profiles.default_saving
            && view
                .provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .and_then(|settings| settings.default_route)
                .is_some_and(|route| route.as_str() == "a")
    })
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Model B");
    click_label(&mut window, "Save");
    wait_for_route_management_state(&mut window, &settings, "model selection saves", |view| {
        view.provider_profiles
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok())
            .is_some_and(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .any(|route| route.id.as_str() == "b" && !route.enabled)
            })
    })
    .await;
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(hull_runtime::host_provider_routes_path(root.path())).unwrap(),
    )
    .unwrap();
    let routes = saved["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 3);
    let unrelated = routes.iter().find(|route| route["id"] == "b").unwrap();
    assert_eq!(unrelated["enabled"], false);
    let older = routes.iter().find(|route| route["id"] == "older").unwrap();
    assert_eq!(older["model"], "model-haiku-4-5");
    assert_eq!(older["enabled"], true);
    assert_eq!(saved["default_route"], "a");
    server.join().unwrap();
}

#[gpui::test]
async fn model_discovery_keeps_saved_selection_when_live_list_changes(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = model_list_server(&[
        r#"{"data":[{"id":"gpt-new"}]}"#,
        r#"{"data":[{"id":"gpt-after-signin"}]}"#,
    ]);
    let routes = serde_json::json!({"default_route":"main","routes":[{
        "id":"main", "provider_id":"local-main", "provider":"chat_completions",
        "preset":"lmstudio", "endpoint":endpoint, "model":"gpt-6"
    }]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.provider_profiles
                .open_models(hull_runtime::RouteId::from("main"), window, cx);
        });
    });
    wait_for_route_management_state(&mut window, &settings, "live models load", |view| {
        view.provider_profiles
            .model_drafts
            .get(&hull_runtime::RouteId::from("main"))
            .is_some_and(|page| {
                !page.loading && page.models.iter().any(|model| model.id == "gpt-new")
            })
    })
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("GPT-6") && item.checked() == Some(true))
        );
    });
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.provider_profiles.credentials_changed(
                &hull_runtime::RouteId::from("main"),
                window,
                cx,
            );
        });
    });
    wait_for_route_management_state(
        &mut window,
        &settings,
        "new sign-in refreshes models",
        |view| {
            view.provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("main"))
                .is_some_and(|page| {
                    !page.loading
                        && page
                            .models
                            .iter()
                            .any(|model| model.id == "gpt-after-signin")
                })
        },
    )
    .await;
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    server.join().unwrap();
}

#[gpui::test]
async fn reopening_model_discovery_can_recover_after_denial(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut buffer = [0; 4096];
        let _ = socket.read(&mut buffer).unwrap();
        socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        let _ = socket.read(&mut buffer).unwrap();
        let body = r#"{"data":[{"id":"recovered"}],"has_more":false}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
    ]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(3),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.contains("The provider denied access."))
            })
        },
    )
    .await;
    assert!(
        !rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Retry model discovery")
    );
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    wait_for_route_management_state(&mut window, &settings, "model discovery recovers", |view| {
        view.provider_profiles
            .model_drafts
            .values()
            .any(|page| !page.loading && page.models.iter().any(|model| model.id == "recovered"))
    })
    .await;
    server.join().unwrap();
}

#[gpui::test]
async fn failed_model_discovery_retries_inline(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (endpoint, server) = model_list_server(&[
        "invalid model response",
        r#"{"data":[{"id":"model-a"},{"id":"model-haiku-4-5"},{"id":"model-haiku-5-5"}],"has_more":false}"#,
    ]);
    let config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
    ]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label.contains("Couldn’t load models."))
            })
        },
    )
    .await;
    let (search, save) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let bounds = |label| {
            items
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
        };
        (bounds("Search models"), bounds("Save"))
    });
    let heading = window.debug_bounds("provider-model-heading").unwrap();
    let help = window.debug_bounds("provider-model-help").unwrap();
    let models = window.debug_bounds("provider-model-list").unwrap();
    assert_eq!(heading.size.height, px(18.));
    assert_eq!(help.size.height, px(16.));
    assert_eq!(help.top() - heading.bottom(), px(crate::theme::spacing::XS));
    assert_eq!(search.top() - help.bottom(), px(crate::theme::spacing::SM));
    assert_eq!(
        models.top() - search.bottom(),
        px(crate::theme::spacing::SM)
    );
    assert_eq!(save.top() - models.bottom(), px(crate::theme::spacing::SM));
    let shown = rendered_labels(&mut window);
    assert!(
        shown.iter().any(|label| label == "Retry model discovery"),
        "the failed list keeps its retry in the provider model page"
    );
    click_label(&mut window, "Retry model discovery");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "discovery retry completes",
        |view| {
            view.provider_profiles
                .model_page
                .as_ref()
                .and_then(|route| view.provider_profiles.model_drafts.get(route))
                .is_some_and(|page| !page.loading)
        },
    )
    .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|row| row.label() == Some("Model Haiku 5.5"))
                && !snapshots.iter().any(|row| {
                    row.label()
                        .is_some_and(|label| label.contains("Couldn’t load models."))
                })
        },
    )
    .await;
    assert!(
        snapshots
            .iter()
            .any(|row| row.label() == Some("Model Haiku 4.5")),
        "the catalog includes older discovered models"
    );
    assert!(
        snapshots
            .iter()
            .any(|row| row.label() == Some("Live list: 3 models")),
        "the provider reports the live catalog count"
    );
    click_label(&mut window, "Search models");
    window.simulate_input("model-haiku-4-5");
    let labels = rendered_labels(&mut window);
    assert!(labels.iter().any(|label| label == "Model Haiku 4.5"));
    assert!(!labels.iter().any(|label| label == "Model Haiku 5.5"));
    server.join().unwrap();
}

#[gpui::test]
async fn complete_catalog_refresh_removes_old_unselected_models_but_keeps_selection(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (endpoint, server) = model_list_server(&[
        r#"{"data":[{"id":"model-a"},{"id":"retired"},{"id":"obsolete"}]}"#,
        r#"{"data":[{"id":"model-a"},{"id":"partial-model"}]}"#,
        r#"{"data":[{"id":"model-a"},{"id":"new-model"}],"has_more":false}"#,
    ]);
    let config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
    ]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    let manage = "Manage OpenAI-compatible 1 models";
    click_label(&mut window, manage);
    wait_for_route_management_state(&mut window, &settings, "initial catalog loads", |view| {
        view.provider_profiles
            .model_page
            .as_ref()
            .and_then(|route| view.provider_profiles.model_drafts.get(route))
            .is_some_and(|page| {
                !page.loading && page.models.iter().any(|model| model.id == "obsolete")
            })
    })
    .await;
    click_label(&mut window, "Retired");
    click_label(&mut window, manage);
    click_label(&mut window, manage);
    wait_for_route_management_state(&mut window, &settings, "partial refresh loads", |view| {
        view.provider_profiles
            .model_page
            .as_ref()
            .and_then(|route| view.provider_profiles.model_drafts.get(route))
            .is_some_and(|page| {
                !page.loading && page.models.iter().any(|model| model.id == "partial-model")
            })
    })
    .await;
    assert!(
        rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Obsolete"),
        "partial response cannot prove an older model was removed"
    );
    assert!(
        rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Partial live list: 2 models"),
        "the partial catalog is not presented as a complete live list"
    );
    click_label(&mut window, manage);
    click_label(&mut window, manage);
    wait_for_route_management_state(
        &mut window,
        &settings,
        "complete replacement loads",
        |view| {
            view.provider_profiles
                .model_page
                .as_ref()
                .and_then(|route| view.provider_profiles.model_drafts.get(route))
                .is_some_and(|page| {
                    !page.loading && page.models.iter().any(|model| model.id == "new-model")
                })
        },
    )
    .await;
    let labels = rendered_labels(&mut window);
    assert!(labels.iter().any(|label| label == "New Model"));
    assert!(
        labels.iter().any(|label| label == "Retired"),
        "unsaved selection remains available"
    );
    assert!(
        !labels
            .iter()
            .any(|label| label == "Obsolete" || label == "Partial Model"),
        "authoritative catalog removes old unselected models"
    );
    server.join().unwrap();
}

#[gpui::test]
async fn reopened_model_page_keeps_replacement_catalog_after_late_response(
    test_cx: &mut TestAppContext,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let first_seen = Arc::new(AtomicBool::new(false));
    let (release, late) = mpsc::channel();
    let server = std::thread::spawn({
        let first_seen = first_seen.clone();
        move || {
            let accept = || {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                loop {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            // Accepted sockets may inherit the listener's nonblocking mode.
                            socket
                                .set_nonblocking(false)
                                .expect("make accepted model socket blocking");
                            break socket;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "model request missing"
                            );
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("accept local model request: {error}"),
                    }
                }
            };
            let mut first = accept();
            read_model_request(&mut first);
            first_seen.store(true, Ordering::Release);
            let mut second = accept();
            read_model_request(&mut second);
            write_model_response(&mut second, r#"{"data":[{"id":"current-catalog-model"}]}"#)
                .unwrap();
            drop(second);
            late.recv_timeout(Duration::from_secs(10)).unwrap();
            // Cancelling the first request can close its socket before the response.
            drop(write_model_response(
                &mut first,
                r#"{"data":[{"id":"obsolete-catalog-model"}]}"#,
            ));
        }
    });
    let config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
    ]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    let manage = "Manage OpenAI-compatible 1 models";
    click_label(&mut window, manage);
    wait_for_route_management_state(
        &mut window,
        &settings,
        "first request reaches loopback",
        |_| first_seen.load(Ordering::Acquire),
    )
    .await;
    click_label(&mut window, manage);
    click_label(&mut window, manage);
    wait_for_route_management_state(
        &mut window,
        &settings,
        "replacement model catalog loads",
        |view| {
            let profiles = &view.provider_profiles;
            profiles
                .model_page
                .as_ref()
                .and_then(|route| profiles.model_drafts.get(route))
                .is_some_and(|page| {
                    !page.loading
                        && page
                            .models
                            .iter()
                            .any(|model| model.id == "current-catalog-model")
                })
        },
    )
    .await;
    release.send(()).unwrap();
    server.join().unwrap();
    window.run_until_parked();
    window.update(|_, cx| {
        let profiles = &settings.read(cx).provider_profiles;
        let page = &profiles.model_drafts[profiles.model_page.as_ref().unwrap()];
        assert!(!page.loading && page.load_error.is_none());
        assert!(
            page.models
                .iter()
                .any(|model| model.id == "current-catalog-model")
        );
        assert!(
            !page
                .models
                .iter()
                .any(|model| model.id == "obsolete-catalog-model")
        );
        assert!(page.selected.iter().any(|model| model == "model-a"));
    });
}

#[gpui::test]
async fn committed_model_save_retries_failed_refresh_without_rewriting(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let route_path = hull_runtime::host_provider_routes_path(root.path());
    let auth_path = root.path().join("provider-auth.json");
    let (endpoint, server) =
        model_list_server(&[r#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#]);
    let mut config = serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
    ]});
    std::fs::write(&route_path, serde_json::to_vec(&config).unwrap()).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    wait_for_route_management_state(&mut window, &settings, "model discovery finishes", |view| {
        view.provider_profiles
            .model_drafts
            .get(&hull_runtime::RouteId::from("a"))
            .is_some_and(|page| !page.loading)
    })
    .await;
    click_label(&mut window, "Model B");
    config["routes"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id":"synthetic-siwc", "provider_id":"synthetic-siwc", "provider":"openai",
            "endpoint":"https://api.openai.com/v1", "model":"unused", "auth":"openai_siwc"
        }));
    std::fs::write(&route_path, serde_json::to_vec(&config).unwrap()).unwrap();
    std::fs::write(&auth_path, b"{").unwrap();
    click_label(&mut window, "Save");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Models saved. Couldn’t refresh provider settings.")
            })
        },
    )
    .await;
    let committed = std::fs::read(&route_path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&committed).unwrap();
    assert!(
        saved["routes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|route| route["model"] == "model-b")
    );
    std::fs::remove_file(&auth_path).unwrap();
    click_toast_retry(&mut window).await;
    wait_for_route_management_state(
        &mut window,
        &settings,
        "committed settings refresh",
        |view| {
            view.provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .is_some_and(|settings| {
                    settings
                        .route_summaries
                        .iter()
                        .any(|route| route.model == "model-b" && route.enabled)
                })
        },
    )
    .await;
    assert_eq!(
        std::fs::read(&route_path).unwrap(),
        committed,
        "Retry must not rewrite committed models"
    );
    server.join().unwrap();
}

#[gpui::test]
async fn failed_model_save_after_switch_never_retries_old_selection(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let route_path = hull_runtime::host_provider_routes_path(root.path());
    let (endpoint, server) = model_list_server(
        &[r#"{"data":[{"id":"model-a"},{"id":"model-a2"},{"id":"model-b"},{"id":"model-b2"}]}"#; 2],
    );
    let config = serde_json::to_vec(&serde_json::json!({"default_route":"a","routes":[
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"},
        {"id":"a2","provider_id":"local-a2","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"credential_route":"a","model":"model-a2"},
        {"id":"b","provider_id":"local-b","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-b"},
        {"id":"b2","provider_id":"local-b2","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"credential_route":"b","model":"model-b2"}
    ]})).unwrap();
    std::fs::write(&route_path, &config).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let (settings, mut window) = open_provider_settings(test_cx, data.host_data());
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "provider A discovery finishes",
        |view| {
            view.provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("a"))
                .is_some_and(|page| !page.loading)
        },
    )
    .await;
    click_label(&mut window, "Model A2");
    std::fs::remove_file(&route_path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&route_path)
            .status()
            .unwrap()
            .success()
    );
    click_label(&mut window, "Save");
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Manage OpenAI-compatible 3 models");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "provider B discovery finishes",
        |view| {
            view.provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("b"))
                .is_some_and(|page| !page.loading)
        },
    )
    .await;
    assert!(
        rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Model B2")
    );
    window.update(|_, cx| {
        assert!(
            settings
                .read(cx)
                .provider_profiles
                .model_drafts
                .values()
                .all(|page| page.failed_models.is_none())
        )
    });
    let pipe = route_path.clone();
    let writer =
        std::thread::spawn(move || std::fs::write(pipe, b"invalid provider config").unwrap());
    writer.join().unwrap();
    window.run_until_parked();
    std::fs::remove_file(&route_path).unwrap();
    assert!(
        !rendered_labels(&mut window)
            .iter()
            .any(|label| label.starts_with("Couldn’t save OpenAI-compatible 1 models."))
    );
    std::fs::write(&route_path, &config).unwrap();
    click_label(&mut window, "Model B2");
    std::fs::remove_file(&route_path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&route_path)
            .status()
            .unwrap()
            .success()
    );
    click_label(&mut window, "Save");
    click_label(&mut window, "Model B2");
    let delayed_path = route_path.clone();
    let writer = std::thread::spawn(move || {
        std::fs::write(delayed_path, b"invalid provider config").unwrap();
    });
    window.run_until_parked();
    writer.join().unwrap();
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Save") && item.disabled() != Some(true))
        },
    )
    .await;
    assert!(
        !rendered_labels(&mut window)
            .iter()
            .any(|label| label.starts_with("Couldn’t save OpenAI-compatible 3 models."))
    );
    std::fs::remove_file(&route_path).unwrap();
    std::fs::write(&route_path, &config).unwrap();
    click_label(&mut window, "Model B2");
    std::fs::write(&route_path, b"invalid provider config").unwrap();
    click_label(&mut window, "Save");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "current provider save fails",
        |view| {
            view.provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("b"))
                .is_some_and(|page| page.failed_models.is_some())
        },
    )
    .await;
    let labels = rendered_labels(&mut window);
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("Couldn’t save OpenAI-compatible 3 models."))
    );
    assert!(
        !labels
            .iter()
            .any(|label| label.starts_with("Couldn’t save OpenAI-compatible 1 models."))
    );
    click_label(&mut window, "Dismiss");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            !items.iter().any(|item| item.label() == Some("Dismiss"))
                && items.iter().any(|item| item.label() == Some("Retry"))
        },
    )
    .await;
    window.update(|_, cx| {
        let page = settings
            .read(cx)
            .provider_profiles
            .model_drafts
            .get(&hull_runtime::RouteId::from("b"))
            .unwrap();
        assert!(
            !page.selected.contains("model-b2"),
            "Dismiss keeps the failed draft"
        );
        assert!(
            page.failed_models.is_some(),
            "Dismiss keeps recovery available"
        );
    });
    std::fs::write(&route_path, &config).unwrap();
    click_label(&mut window, "Retry");
    window.update(|_, cx| {
        assert!(
            settings
                .read(cx)
                .provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("b"))
                .unwrap()
                .failed_models
                .is_none(),
            "B Retry starts B save"
        )
    });
    wait_for_route_management_state(&mut window, &settings, "second provider saves", |view| {
        view.provider_profiles
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok())
            .is_some_and(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .any(|route| route.id.as_str() == "b2" && !route.enabled)
            })
    })
    .await;
    assert!(
        !rendered_labels(&mut window)
            .iter()
            .any(|label| label.starts_with("Couldn’t save OpenAI-compatible 1 models."))
    );
    let before_old_save = std::fs::read(&route_path).unwrap();
    click_label(&mut window, "Model B2");
    std::fs::remove_file(&route_path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&route_path)
            .status()
            .unwrap()
            .success()
    );
    click_label(&mut window, "Save");
    click_label(&mut window, "Model B2");
    let delayed_path = route_path.clone();
    let writer = std::thread::spawn(move || std::fs::write(delayed_path, before_old_save).unwrap());
    window.run_until_parked();
    writer.join().unwrap();
    wait_for_route_management_state(&mut window, &settings, "older save commits", |view| {
        view.provider_profiles
            .data
            .as_ref()
            .and_then(|data| data.current_route_settings().ok())
            .is_some_and(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .any(|route| route.id.as_str() == "b2" && route.enabled)
            })
    })
    .await;
    window.update(|_, cx| {
        assert!(
            !settings
                .read(cx)
                .provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("b"))
                .unwrap()
                .selected
                .contains("model-b2"),
            "newer draft is retained after the older write commits"
        );
    });
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Save") && item.disabled() != Some(true))
        },
    )
    .await;
    click_label(&mut window, "Save");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "newer draft saves explicitly",
        |view| {
            view.provider_profiles
                .data
                .as_ref()
                .and_then(|data| data.current_route_settings().ok())
                .is_some_and(|settings| {
                    settings
                        .route_summaries
                        .iter()
                        .any(|route| route.id.as_str() == "b2" && !route.enabled)
                })
        },
    )
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    click_label(&mut window, "Model A2");
    click_label(&mut window, "Model B2");
    click_label(&mut window, "Save");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "first provider explicit save succeeds",
        |view| {
            view.provider_profiles
                .model_drafts
                .values()
                .all(|page| page.failed_models.is_none())
                && view
                    .provider_profiles
                    .data
                    .as_ref()
                    .and_then(|data| data.current_route_settings().ok())
                    .is_some_and(|settings| {
                        settings.route_summaries.iter().any(|route| {
                            route.model == "model-b2"
                                && route.enabled
                                && route
                                    .credential_route
                                    .as_ref()
                                    .is_some_and(|base| base.as_str() == "a")
                        })
                    })
        },
    )
    .await;
    window.update(|_, cx| {
        assert!(
            settings
                .read(cx)
                .provider_profiles
                .model_drafts
                .get(&hull_runtime::RouteId::from("a"))
                .unwrap()
                .selected
                .contains("model-a2"),
            "newer draft remains selected"
        );
    });
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&route_path).unwrap()).unwrap();
    let routes = saved["routes"].as_array().unwrap();
    assert_ne!(
        routes.iter().find(|route| route["id"] == "a2").unwrap()["enabled"],
        false
    );
    assert!(
        routes
            .iter()
            .any(|route| route["credential_route"] == "a" && route["model"] == "model-b2")
    );
    assert_eq!(
        routes.iter().find(|route| route["id"] == "b2").unwrap()["enabled"],
        false
    );
    server.join().unwrap();
}

#[gpui::test]
async fn canceling_provider_setup_does_not_persist_a_route(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let before = route_snapshot(&settings, &mut window);

    focus_and_activate_add_provider(&mut window, "enter");
    focus_and_activate_control(&mut window, "OpenAI. Connect with an API key");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "OpenAI provider setup opens",
        |view| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .is_some_and(|flow| flow.provider == ProviderRouteSetupKind::OpenAiApiKey)
        },
    )
    .await;
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let flow = settings
            .read(cx)
            .provider_profiles
            .route_management
            .flow
            .as_ref()
            .expect("provider setup is open");
        assert!(flow.api_key.focus_handle(cx).is_focused(window));
    });
    set_synthetic_api_key(&mut window, &settings);
    close_provider_chooser_with_escape(&mut window);
    wait_for_route_management_state(
        &mut window,
        &settings,
        "provider setup closes after cancellation",
        |view| view.provider_profiles.route_management.flow.is_none(),
    )
    .await;

    assert_eq!(
        route_snapshot(&settings, &mut window),
        before,
        "cancel does not persist a route"
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn add_provider_opens_on_release_and_allows_press_to_cancel(test_cx: &mut TestAppContext) {
    let (_root, mut host, _settings, mut window) = fresh_provider_settings(test_cx).await;
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Add provider"))
            .expect("Add provider")
            .bounds()
    });
    let inside = bounds.center();
    let outside = gpui::point(px(0.), px(0.));
    window.simulate_mouse_move(inside, None, gpui::Modifiers::default());
    window.simulate_mouse_down(inside, gpui::MouseButton::Left, gpui::Modifiers::default());
    assert!(
        !window.update(gpui_component::WindowExt::has_active_dialog),
        "press alone must not open the dialog"
    );
    window.simulate_mouse_move(
        outside,
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::default(),
    );
    window.simulate_mouse_up(outside, gpui::MouseButton::Left, gpui::Modifiers::default());
    assert!(
        !window.update(gpui_component::WindowExt::has_active_dialog),
        "releasing outside cancels the press"
    );
    window.simulate_click(inside, gpui::Modifiers::default());
    assert_provider_chooser_open(&mut window, "click");
    close_provider_chooser_with_escape(&mut window);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn add_provider_dialog_opens_with_enter_and_space(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let add_enabled = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            view.provider_profiles.route_management.can_add_route()
        })
    });
    assert!(add_enabled, "provider Add trigger is enabled");

    for key in ["enter", "space"] {
        focus_and_activate_add_provider(&mut window, key);
        assert_provider_chooser_open(&mut window, key);
        assert_provider_choices_have_minimum_height(&mut window);
        close_provider_chooser_with_escape(&mut window);
    }

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

fn focus_and_activate_add_provider(window: &mut VisualTestContext, key: &str) {
    let mut focused = false;
    for _ in 0..32 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        focused = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Add provider") && snapshot.focused() == Some(true)
                })
        });
        if focused {
            break;
        }
    }
    assert!(focused, "Add provider is keyboard focusable");
    let keystroke = Keystroke::parse(key).expect("valid button activation key");
    window.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(KeyUpEvent { keystroke });
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
}

fn assert_provider_chooser_open(window: &mut VisualTestContext, key: &str) {
    let labels = rendered_labels(window);
    let dialog_open = window.update(gpui_component::WindowExt::has_active_dialog);
    assert!(dialog_open, "{key} opens the Add provider dialog");
    assert!(
        labels
            .iter()
            .any(|label| label == "OpenAI. Connect with an API key"),
        "{key} opens the provider chooser"
    );
    assert!(
        labels.iter().any(|label| label == "Cancel"),
        "{key} opens the configured dialog footer"
    );
}

fn assert_provider_choices_have_minimum_height(window: &mut VisualTestContext) {
    let minimum_choice_height =
        px(crate::theme::LIST_ROW_HEIGHT + crate::theme::spacing::XXS * 2.0);
    for label in [
        "OpenAI. Connect with an API key",
        "Anthropic. Connect with an API key",
        "OpenRouter. Access models through OpenRouter",
        "OpenAI-compatible. Local servers and compatible APIs",
    ] {
        let bounds = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|snapshot| snapshot.label() == Some(label))
                .map(|snapshot| snapshot.bounds())
        });
        let bounds = bounds.expect("provider choice is laid out");
        assert!(
            bounds.size.height >= minimum_choice_height,
            "{label} reserves enough height for its title, subtitle, and shared padding"
        );
    }
}

fn close_provider_chooser_with_escape(window: &mut VisualTestContext) {
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let dialog_open = window.update(gpui_component::WindowExt::has_active_dialog);
    assert!(!dialog_open, "Escape closes the provider chooser");
}

#[gpui::test]
async fn reopening_provider_setup_starts_with_an_empty_key(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    focus_and_activate_add_provider(&mut window, "enter");
    let labels = rendered_labels(&mut window);
    assert!(
        labels.iter().any(|label| label == "Cancel"),
        "keyboard activation opens the configured dialog footer"
    );
    focus_and_activate_control(&mut window, "OpenAI. Connect with an API key");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "first provider setup opens",
        |view| view.provider_profiles.route_management.flow.is_some(),
    )
    .await;
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let view = settings.read(cx);
        let flow = view
            .provider_profiles
            .route_management
            .flow
            .as_ref()
            .unwrap();
        assert!(
            flow.api_key.focus_handle(cx).is_focused(window),
            "provider form receives focus"
        );
    });
    set_synthetic_api_key(&mut window, &settings);
    close_provider_chooser_with_escape(&mut window);
    let focus_returned = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|snapshot| {
                snapshot.label() == Some("Add provider") && snapshot.focused() == Some(true)
            })
    });
    assert!(focus_returned, "Escape returns focus to Add provider");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "first provider setup closes",
        |view| view.provider_profiles.route_management.flow.is_none(),
    )
    .await;

    focus_and_activate_add_provider(&mut window, "enter");
    focus_and_activate_control(&mut window, "OpenAI. Connect with an API key");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "reopened provider setup opens",
        |view| view.provider_profiles.route_management.flow.is_some(),
    )
    .await;
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let key_was_cleared = window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            let input = &view
                .provider_profiles
                .route_management
                .flow
                .as_ref()
                .expect("new OpenAI setup is open")
                .api_key;
            input.read(cx).value().is_empty()
        })
    });
    assert!(
        key_was_cleared,
        "cancel clears the API key from the next setup"
    );
    close_provider_chooser_with_escape(&mut window);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

fn focus_and_activate_control(window: &mut VisualTestContext, label: &str) {
    for _ in 0..32 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        let focused = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some(label) && snapshot.focused() == Some(true))
        });
        if focused {
            let keystroke = Keystroke::parse("enter").unwrap();
            window.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(KeyUpEvent { keystroke });
            return;
        }
    }
    panic!("{label} is not keyboard focusable");
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises compact preview wheel, focus, selection and footer through the mounted dialog."
)]
async fn tab_reveals_provider_preview_models_in_a_short_window(test_cx: &mut TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let (endpoint, server) = model_list_server(&[
        r#"{"data":[{"id":"model-0"},{"id":"model-1"},{"id":"model-2"},{"id":"model-3"},{"id":"model-4"},{"id":"model-5"},{"id":"model-6"},{"id":"model-7"},{"id":"model-8"},{"id":"model-9"}]}"#,
    ]);
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    wait_for_route_management_state(&mut window, &settings, "provider settings load", |view| {
        view.provider_profiles.route_management.is_loaded()
    })
    .await;
    click_label(&mut window, "Add provider");
    click_label(
        &mut window,
        "OpenAI-compatible. Local servers and compatible APIs",
    );
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            let flow = view
                .provider_profiles
                .route_management
                .flow
                .as_ref()
                .unwrap();
            flow.server_url.update(cx, |input, cx| {
                input.set_value(endpoint.clone(), window, cx)
            });
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    for selector in ["provider-server-label", "provider-key-label"] {
        assert_eq!(window.debug_bounds(selector).unwrap().size.height, px(18.));
    }
    for label in ["Server URL", "API key"] {
        click_label(&mut window, label);
        let enter = gpui::Keystroke::parse("enter").unwrap();
        window.simulate_event(gpui::KeyDownEvent {
            keystroke: enter.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
        window.update(|_, cx| {
            let flow = settings
                .read(cx)
                .provider_profiles
                .route_management
                .flow
                .as_ref()
                .unwrap();
            assert!(
                !flow.previewing && flow.preview.is_none(),
                "Enter in {label} must not dismiss or submit the form"
            );
        });
    }
    click_label(&mut window, "Check provider models");
    wait_for_route_management_state(&mut window, &settings, "model preview completes", |view| {
        view.provider_profiles
            .route_management
            .flow
            .as_ref()
            .is_some_and(|flow| !flow.previewing && flow.preview.is_some())
    })
    .await;
    window.update(|window, cx| {
        let flow = settings
            .read(cx)
            .provider_profiles
            .route_management
            .flow
            .as_ref()
            .unwrap();
        let focus = flow.server_url.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let key_top = window.debug_bounds("provider-key-input").unwrap().top();
    window.update(|window, cx| {
        let management = &settings.read(cx).provider_profiles.route_management;
        let scroll = management.dialog_scroll.clone();
        let focus = management
            .flow
            .as_ref()
            .unwrap()
            .api_key
            .read(cx)
            .focus_handle(cx);
        let offset = scroll.offset();
        scroll.set_offset(gpui::point(
            offset.x,
            offset.y + scroll.bounds().top() - key_top - px(1.),
        ));
        window.draw(cx).clear(cx);
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let key_bounds = window.debug_bounds("provider-key-input").unwrap();
    window.update(|_, cx| {
        let viewport = settings
            .read(cx)
            .provider_profiles
            .route_management
            .dialog_scroll
            .bounds();
        assert!(
            key_bounds.top() >= viewport.top() + px(crate::theme::spacing::XXS),
            "key {key_bounds:?}, viewport {viewport:?}"
        );
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let flow = settings
            .read(cx)
            .provider_profiles
            .route_management
            .flow
            .as_ref()
            .unwrap();
        assert!(flow.server_url.read(cx).focus_handle(cx).is_focused(window));
    });
    let mut saw_first = false;
    for _ in 0..20 {
        window.simulate_keystrokes("tab");
        saw_first = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Model 0") && item.focused() == Some(true))
        });
        if saw_first {
            break;
        }
    }
    assert!(saw_first, "Tab reaches the first preview model");
    let (position, outer_before) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let management = &settings.read(cx).provider_profiles.route_management;
        let bounds = management.model_scroll.bounds();
        let visible_top = bounds.top().max(management.dialog_scroll.bounds().top());
        assert!(visible_top + px(10.) < management.dialog_scroll.bounds().bottom());
        (
            gpui::point(bounds.center().x, visible_top + px(10.)),
            management.dialog_scroll.offset(),
        )
    });
    window.simulate_mouse_move(position, None, gpui::Modifiers::default());
    window.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-40.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let management = &settings.read(cx).provider_profiles.route_management;
        assert!(
            management.model_scroll.offset().y < px(0.),
            "wheel must scroll model viewport: position {position:?}, model bounds {:?}, model offset {:?}, outer bounds {:?}, outer offset {:?}",
            management.model_scroll.bounds(), management.model_scroll.offset(), management.dialog_scroll.bounds(), management.dialog_scroll.offset()
        );
        assert_eq!(
            management.dialog_scroll.offset(),
            outer_before,
            "wheel stays in model viewport"
        );
        management
            .model_scroll
            .set_offset(gpui::point(px(0.), px(0.)));
    });
    let mut saw_last = false;
    for _ in 0..30 {
        window.simulate_keystrokes("tab");
        let found = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            saw_first |= snapshots
                .iter()
                .any(|item| item.label() == Some("Model 0") && item.focused() == Some(true));
            let footer = snapshots
                .iter()
                .find(|item| item.label() == Some("Cancel"))
                .map(|item| item.bounds().top());
            snapshots
                .iter()
                .find(|item| item.label() == Some("Model 9") && item.focused() == Some(true))
                .and_then(|item| {
                    footer.map(|top| {
                        (
                            item.bounds(),
                            top,
                            settings
                                .read(cx)
                                .provider_profiles
                                .route_management
                                .model_scroll
                                .bounds(),
                        )
                    })
                })
        });
        if let Some((bounds, footer_top, viewport)) = found {
            let inset = px(crate::theme::spacing::XXS);
            assert!(
                bounds.left() - inset >= viewport.left()
                    && bounds.right() + inset <= viewport.right(),
                "focused model ring outside viewport: {bounds:?}, {viewport:?}"
            );
            assert!(saw_first, "Tab reaches first model before last");
            assert!(
                bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
                "focused model must be inside the model viewport: {bounds:?}, {viewport:?}"
            );
            assert!(
                bounds.bottom() <= footer_top,
                "focused last model {bounds:?} under footer at {footer_top:?}"
            );
            saw_last = true;
            break;
        }
    }
    assert!(saw_first, "Tab reaches the first preview model");
    assert!(saw_last, "Tab reveals the last preview model");
    let row_position = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Model 9"))
            .expect("last model")
            .bounds()
            .center()
    });
    window.simulate_click(row_position, gpui::Modifiers::default());
    window.update(|_, cx| {
        settings.update(cx, |view, _| {
            let flow = view
                .provider_profiles
                .route_management
                .flow
                .as_mut()
                .unwrap();
            assert_eq!(
                flow.selected_model_id.as_deref(),
                Some("model-9"),
                "pointer selection reaches the callback"
            );
            flow.selected_model_id = None;
        });
    });
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    wait_for_route_management_state(
        &mut window,
        &settings,
        "last model selected by Enter",
        |view| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .is_some_and(|flow| flow.selected_model_id.as_deref() == Some("model-9"))
        },
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Add selected provider route") && item.visible()),
            "footer remains reachable"
        );
    });
    let mut footer_focused = false;
    for _ in 0..20 {
        window.simulate_keystrokes("tab");
        footer_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Add selected provider route")
                        && item.focused() == Some(true)
                })
        });
        if footer_focused {
            break;
        }
    }
    assert!(
        footer_focused,
        "selected provider footer is keyboard reachable"
    );
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    wait_for_route_management_state(
        &mut window,
        &settings,
        "provider added by keyboard",
        |view| {
            view.provider_profiles
                .route_management
                .routes()
                .is_some_and(|routes| routes.iter().any(|route| route.model_id == "model-9"))
        },
    )
    .await;
    server.join().unwrap();
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the provider Add journey through the mounted Settings view and a local model endpoint."
)]
async fn adding_first_route_from_fresh_settings_preserves_default_and_uses_preview_models(
    test_cx: &mut TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = tempfile::tempdir().expect("temporary host data directory");
    let route_path = hull_runtime::host_provider_routes_path(root.path());
    assert!(
        !route_path.exists(),
        "fresh data starts without provider routes"
    );
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_owned())
        .expect("scratch host runtime starts");
    assert!(
        !route_path.exists(),
        "host startup leaves route setup explicit"
    );
    let data = host.data();
    let (endpoint, server) = model_list_server(&[
        r#"{"data":[{"id":"model-a"},{"id":"model-b"},{"id":"model-haiku-4-5"},{"id":"model-haiku-5-5"}]}"#,
    ]);
    let (settings, mut window) = open_provider_settings(test_cx, data);
    assert!(
        route_path.exists(),
        "opening Providers initializes default routes"
    );
    wait_for_route_management_state(
        &mut window,
        &settings,
        "route snapshot loads before adding a route",
        |view| view.provider_profiles.route_management.is_loaded(),
    )
    .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let initial_default = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            view.provider_profiles
                .route_management
                .routes()
                .and_then(|routes| routes.iter().find(|route| route.is_default))
                .map(|route| {
                    (
                        route.provider_name,
                        route.display_name.clone(),
                        route.model_id.clone(),
                        route.credential_mode,
                    )
                })
                .expect("initial default provider route")
        })
    });
    assert_eq!(
        initial_default.3,
        ProviderRouteCredentialMode::Subscription,
        "first-route setup keeps subscription auth separate"
    );
    click_label(&mut window, "Add provider");
    click_label(
        &mut window,
        "OpenAI-compatible. Local servers and compatible APIs",
    );
    wait_for_route_management_state(
        &mut window,
        &settings,
        "compatible-provider setup opens",
        |view| view.provider_profiles.route_management.flow.is_some(),
    )
    .await;
    window.update(|window, cx| window.draw(cx).clear(cx));

    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            let flow = view
                .provider_profiles
                .route_management
                .flow
                .as_ref()
                .expect("compatible-provider setup is open");
            flow.server_url.update(cx, |input, cx| {
                input.set_value(endpoint.clone(), window, cx);
            });
        });
    });
    click_label(&mut window, "Check provider models");

    wait_for_route_management_state(&mut window, &settings, "model preview completes", |view| {
        view.provider_profiles
            .route_management
            .flow
            .as_ref()
            .is_some_and(|flow| !flow.previewing && flow.preview.is_some())
    })
    .await;
    let completeness = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            let route_management = &view.provider_profiles.route_management;
            let flow = route_management.flow.as_ref().expect("setup remains open");
            let preview = flow.preview.as_ref().expect("model preview completed");
            assert_eq!(
                preview.model_ids,
                ["model-a", "model-b", "model-haiku-4-5", "model-haiku-5-5"]
            );
            preview.completeness
        })
    });
    assert_eq!(
        completeness,
        hull_runtime::ModelListCompleteness::Incomplete
    );
    server.join().expect("local model endpoint completes");

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let action = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Add selected provider route"))
            .expect("the preview keeps its Add action in the dialog footer");
        assert_eq!(action.disabled(), Some(true), "selection must be explicit");
    });
    let labels = rendered_labels(&mut window);
    assert!(labels.iter().any(|label| label == "Model Haiku 4.5"));
    assert!(labels.iter().any(|label| label == "Model Haiku 5.5"));
    click_label(&mut window, "Model Haiku 4.5");
    wait_for_route_management_state(&mut window, &settings, "older model is selected", |view| {
        view.provider_profiles
            .route_management
            .flow
            .as_ref()
            .is_some_and(|flow| flow.selected_model_id.as_deref() == Some("model-haiku-4-5"))
    })
    .await;
    click_label(&mut window, "Model A");
    wait_for_route_management_state(&mut window, &settings, "model-a becomes selected", |view| {
        view.provider_profiles
            .route_management
            .flow
            .as_ref()
            .is_some_and(|flow| flow.selected_model_id.as_deref() == Some("model-a"))
    })
    .await;
    let original_routes = std::fs::read(&route_path).unwrap();
    std::fs::remove_file(&route_path).unwrap();
    click_label(&mut window, "Add selected provider route");
    wait_for_route_management_state(&mut window, &settings, "provider save fails", |view| {
        let management = &view.provider_profiles.route_management;
        management.operation == super::RouteOperation::Idle && management.retry_add.is_some()
    })
    .await;
    std::fs::write(&route_path, original_routes).unwrap();
    let items = rendered_labels(&mut window);
    assert_eq!(items.iter().filter(|label| *label == "Retry").count(), 1);
    let stale_retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label() == Some("Retry")
                    && item.path().last()
                        == Some(&gpui::ElementId::from("settings-provider-add-retry"))
            })
            .expect("toast Retry before expiry")
            .bounds()
            .center()
    });
    window.update(|_, cx| {
        settings.update(cx, |view, _| {
            let (_, _, _, identity) = view
                .provider_profiles
                .route_management
                .retry_add
                .as_mut()
                .expect("failed add identity remains current");
            *identity = std::rc::Rc::new(());
        });
    });
    window.simulate_click(stale_retry, gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| {
        let management = &settings.read(cx).provider_profiles.route_management;
        assert!(
            matches!(management.operation, super::RouteOperation::Idle),
            "a stale toast Retry cannot start a save for a replaced failure"
        );
        assert!(
            !management
                .routes()
                .is_some_and(|routes| routes.iter().any(|route| route.model_id == "model-a"))
        );
    });
    let clock = test_cx.executor();
    clock.advance_clock(std::time::Duration::from_secs(8));
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        assert!(
            settings
                .read(cx)
                .provider_profiles
                .route_management
                .retry_add
                .is_some()
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let mut retries = items.iter().filter(|item| item.label() == Some("Retry"));
        let retry = retries.next().expect("content Retry after expiry");
        assert_eq!(
            retry.path().last(),
            Some(&gpui::ElementId::from(
                "settings-provider-add-content-retry"
            ))
        );
        assert!(retries.next().is_none());
    });
    click_label(&mut window, "Retry");

    wait_for_route_management_state(
        &mut window,
        &settings,
        "selected provider route is added",
        |view| {
            view.provider_profiles.route_management.operation != super::RouteOperation::Adding
                && view
                    .provider_profiles
                    .route_management
                    .routes()
                    .is_some_and(|routes| {
                        routes.iter().any(|route| {
                            route.model_id == "model-a"
                                && route.credential_mode == ProviderRouteCredentialMode::Keyless
                        })
                    })
        },
    )
    .await;
    let labels = rendered_labels(&mut window);
    assert!(!labels.iter().any(|label| {
        label == "Check provider models" || label == "Add selected provider route"
    }));
    let added_default = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            let route_management = &view.provider_profiles.route_management;
            route_management
                .routes()
                .and_then(|routes| routes.iter().find(|route| route.is_default))
                .map(|route| {
                    (
                        route.provider_name,
                        route.display_name.clone(),
                        route.model_id.clone(),
                        route.credential_mode,
                    )
                })
                .expect("default route remains configured")
        })
    });
    assert_eq!(
        added_default, initial_default,
        "adding a route preserves the default"
    );

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

async fn wait_for_route_management_state(
    window: &mut VisualTestContext,
    settings: &gpui::Entity<SettingsView>,
    expected: &'static str,
    predicate: impl Fn(&SettingsView) -> bool,
) {
    window
        .real_condition_for(settings, Duration::from_secs(30), expected, |view, _| {
            predicate(view)
        })
        .await;
}

fn route_snapshot(
    settings: &gpui::Entity<SettingsView>,
    window: &mut VisualTestContext,
) -> hull_runtime::ProviderRouteSnapshot {
    window.update(|_, cx| {
        settings.update(cx, |view, _| {
            view.provider_profiles
                .route_management
                .snapshot
                .clone()
                .expect("provider route snapshot is loaded")
        })
    })
}

async fn fresh_provider_settings(
    test_cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    crate::runtime_data::RuntimeHost,
    gpui::Entity<SettingsView>,
    VisualTestContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("temporary host data directory");
    let host = crate::runtime_data::test_support::start_test_host(root.path().to_owned())
        .expect("scratch host runtime starts");
    let (settings, mut window) = open_provider_settings(test_cx, host.data());
    wait_for_route_management_state(
        &mut window,
        &settings,
        "route snapshot loads for fresh settings",
        |view| view.provider_profiles.route_management.is_loaded(),
    )
    .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    (root, host, settings, window)
}

fn set_synthetic_api_key(window: &mut VisualTestContext, settings: &gpui::Entity<SettingsView>) {
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            let input = &view
                .provider_profiles
                .route_management
                .flow
                .as_ref()
                .expect("OpenAI setup is open")
                .api_key;
            input.update(cx, |input, cx| {
                input.set_value("synthetic-key-not-saved".to_owned(), window, cx);
            });
        });
    });
}

fn open_provider_settings(
    test_cx: &mut TestAppContext,
    data: crate::runtime_data::RuntimeHostData,
) -> (gpui::Entity<SettingsView>, VisualTestContext) {
    let (window_handle, settings) = test_cx
        .update(|cx| {
            gpui_kit::open_window(gpui::WindowOptions::default(), cx, move |window, cx| {
                let settings = cx.new(|cx| SettingsView::new(window, cx));
                settings.update(cx, |view, cx| view.set_runtime_state(Some(data), false, cx));
                settings
            })
        })
        .expect("Providers Settings window opens");
    let window = VisualTestContext::from_window(window_handle, test_cx);
    (settings, window)
}

fn append_openrouter_route(data_dir: &std::path::Path) {
    let path = hull_runtime::host_provider_routes_path(data_dir);
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("default route file")).unwrap();
    document["routes"]
        .as_array_mut()
        .expect("routes list")
        .push(serde_json::json!({
            "id": "openrouter-test-route",
            "provider_id": "openrouter-test-provider",
            "provider": "openrouter",
            "endpoint": "https://openrouter.ai/api/v1",
            "model": "openai/gpt-4o-mini",
            "auth": "api_key"
        }));
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&document).expect("serialize test routes"),
    )
    .expect("write test route");
}

fn model_list_server(bodies: &'static [&'static str]) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local model endpoint");
    let endpoint = format!(
        "http://{}/v1",
        listener.local_addr().expect("endpoint address")
    );
    let server = std::thread::spawn(move || {
        for body in bodies {
            let (mut socket, _) = listener.accept().expect("preview request reaches server");
            read_model_request(&mut socket);
            write_model_response(&mut socket, body).expect("write model response");
        }
    });
    (endpoint, server)
}

fn read_model_request(socket: &mut std::net::TcpStream) {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let count = socket.read(&mut buffer).expect("read model request");
        assert_ne!(count, 0, "model request ends before headers");
        request.extend_from_slice(&buffer[..count]);
    }
    assert!(request.starts_with(b"GET /v1/models HTTP/1.1"));
}

fn write_model_response(socket: &mut std::net::TcpStream, body: &str) -> std::io::Result<()> {
    write!(
        socket,
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )?;
    socket.flush()
}

fn rendered_labels(window: &mut VisualTestContext) -> Vec<String> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .collect()
    })
}

async fn click_toast_retry(window: &mut VisualTestContext) {
    let height = window.update(|window, _| window.bounds().size.height);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Retry")
                    && snapshot.bounds().origin.y + snapshot.bounds().size.height <= height
            })
        },
    )
    .await;
    click_label(window, "Retry");
}

fn click_label(window: &mut VisualTestContext, label: &'static str) {
    let (snapshot, labels) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let labels = snapshots
            .iter()
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .collect::<Vec<_>>();
        let snapshot = snapshots
            .into_iter()
            .find(|snapshot| snapshot.label() == Some(label));
        (snapshot, labels)
    });
    let snapshot = snapshot
        .unwrap_or_else(|| panic!("expected visible control {label}; found labels {labels:?}"));
    window.simulate_click(snapshot.bounds().center(), gpui::Modifiers::default());
}
