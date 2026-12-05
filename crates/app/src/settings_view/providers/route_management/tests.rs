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
async fn keyless_catalog_http_failures_show_the_providers_reason(test_cx: &mut TestAppContext) {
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
    let set_busy = |window: &mut VisualTestContext, provider| {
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

/// Settings over a host with three routes on one local endpoint; `bodies` are its model lists.
async fn model_page_settings(
    test_cx: &mut TestAppContext,
    bodies: &'static [&'static str],
    routes: usize,
) -> (
    gpui::Entity<SettingsView>,
    VisualTestContext,
    tempfile::TempDir,
    std::thread::JoinHandle<()>,
    Box<dyn std::any::Any>,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (endpoint, server) = model_list_server(bodies);
    let all = serde_json::json!([
        {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-haiku-5-5"},
        {"id":"b","provider_id":"local-b","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"credential_route":"a","model":"model-b"},
        {"id":"older","provider_id":"local-older","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"credential_route":"a","model":"model-haiku-4-5"}
    ]);
    let config =
        serde_json::json!({"default_route":"a","routes":all.as_array().unwrap()[..routes]});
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
    window.update(|_, cx| settings.update(cx, |view, cx| view.enter(cx)));
    // The Runtime stops when its handle drops, so the caller keeps these for the whole test.
    (
        settings,
        window,
        root,
        server,
        Box::new((runtime, executor, data)),
    )
}

#[gpui::test]
async fn toggling_a_provider_model_saves_it_without_deleting_routes(test_cx: &mut TestAppContext) {
    let (settings, mut window, root, server, _runtime) = model_page_settings(
        test_cx,
        &[r#"{"data":[{"id":"model-haiku-4-5"},{"id":"model-haiku-5-5"},{"id":"model-b"}]}"#],
        3,
    )
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(3),
        |snapshots| snapshots.iter().any(|row| row.label() == Some("Model B")),
    )
    .await;
    let snapshots = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
    });
    let checked = |label: &str| {
        snapshots
            .iter()
            .find(|row| row.label() == Some(label) && row.checked().is_some())
            .and_then(|row| row.checked())
    };
    assert_eq!(
        checked("Model Haiku 5.5"),
        Some(true),
        "the default stays checked"
    );
    assert_eq!(
        checked("Model Haiku 4.5"),
        Some(true),
        "the older model stays checked"
    );
    click_label(&mut window, "Model B");
    wait_for_route_management_state(&mut window, &settings, "model choice saves", |view| {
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
    let older = routes.iter().find(|route| route["id"] == "older").unwrap();
    assert_eq!(older["enabled"], true);
    assert_eq!(saved["default_route"], "a");
    server.join().unwrap();
}

#[gpui::test]
async fn failed_model_list_offers_retry_that_loads_it(test_cx: &mut TestAppContext) {
    let (_settings, mut window, _root, server, _runtime) = model_page_settings(
        test_cx,
        &[
            "invalid model response",
            r#"{"data":[{"id":"model-haiku-4-5"},{"id":"model-haiku-5-5"},{"id":"model-b"}]}"#,
        ],
        1,
    )
    .await;
    click_label(&mut window, "Manage OpenAI-compatible 1 models");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|row| {
                row.label()
                    .is_some_and(|label| label.contains("Couldn’t load models."))
            })
        },
    )
    .await;
    click_label(&mut window, "Retry");
    crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|row| row.label() == Some("Model B"))
                && !snapshots.iter().any(|row| {
                    row.label()
                        .is_some_and(|label| label.contains("Couldn’t load models."))
                })
        },
    )
    .await;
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

fn click_label(window: &mut VisualTestContext, label: &'static str) {
    // A click only reaches the control the pointer is over, so move there, lay out again and
    // click once the control stops moving.
    let find = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            let labels = snapshots
                .iter()
                .filter_map(|snapshot| snapshot.label().map(str::to_owned))
                .collect::<Vec<_>>();
            snapshots
                .into_iter()
                .find(|snapshot| snapshot.label() == Some(label))
                .map(|snapshot| snapshot.bounds().center())
                .unwrap_or_else(|| {
                    panic!("expected visible control {label}; found labels {labels:?}")
                })
        })
    };
    let mut center = find(window);
    for _ in 0..3 {
        window.simulate_mouse_move(center, None, gpui::Modifiers::default());
        let settled = find(window);
        if settled == center {
            break;
        }
        center = settled;
    }
    window.simulate_click(center, gpui::Modifiers::default());
}
