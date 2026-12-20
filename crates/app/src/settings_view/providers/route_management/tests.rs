use crate::{
    settings_view::{SettingsView, pages::SettingsPage},
    test_wait::RealCondition as _,
};
use gpui::{AppContext, Focusable, KeyDownEvent, KeyUpEvent, TestAppContext, VisualTestContext};
use hull_runtime::{ProviderRouteCredentialMode, ProviderRouteSetupKind, auth::AuthProvider};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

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
async fn reentering_settings_keeps_provider_edits_but_a_new_host_reloads_them(
    test_cx: &mut TestAppContext,
) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;

    focus_and_activate_add_provider(&mut window, "enter");
    focus_and_activate_control(&mut window, "OpenAI. Connect with an API key");
    wait_for_route_management_state(
        &mut window,
        &settings,
        "provider setup opens before Settings is re-entered",
        |view| view.provider_profiles.route_management.flow.is_some(),
    )
    .await;
    set_synthetic_api_key(&mut window, &settings);

    let same_host = host.data();
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_state(Some(same_host), false, cx)
        });
    });
    window.update(|_, cx| {
        let flow = settings
            .read(cx)
            .provider_profiles
            .route_management
            .flow
            .as_ref()
            .expect("same-host settings refresh keeps the unsaved provider setup");
        assert_eq!(
            flow.api_key.read(cx).value(),
            "synthetic-key-not-saved",
            "same-host refresh does not replace the in-progress provider edit"
        );
    });

    let replacement_root = tempfile::tempdir().expect("replacement host directory");
    let mut replacement =
        crate::runtime_data::test_support::start_test_host(replacement_root.path().to_owned())
            .expect("replacement host starts");
    let replacement_data = replacement.data();
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_state(Some(replacement_data), false, cx)
        });
    });
    window.update(|_, cx| {
        assert!(
            settings
                .read(cx)
                .provider_profiles
                .route_management
                .flow
                .is_none(),
            "a real host change clears an edit scoped to the previous host"
        );
    });
    wait_for_route_management_state(
        &mut window,
        &settings,
        "provider routes reload after a real host change",
        |view| view.provider_profiles.route_management.is_loaded(),
    )
    .await;

    crate::runtime_data::test_support::shutdown_test_host(&mut replacement);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn retrying_provider_profiles_recovers_after_the_route_file_is_repaired(
    test_cx: &mut TestAppContext,
) {
    let (root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let route_path = hull_runtime::host_provider_routes_path(root.path());
    let saved = std::fs::read(&route_path).expect("provider route settings are saved");
    std::fs::write(&route_path, "{").expect("make the provider route settings unreadable");

    window.update(|_, cx| {
        settings.update(cx, |view, cx| view.provider_profiles.reload_profiles(cx));
    });
    window.update(|_, cx| {
        assert!(
            settings.read(cx).provider_profiles.load_error.is_some(),
            "an unreadable route file exposes a retryable provider-profile error"
        );
    });

    std::fs::write(&route_path, saved).expect("repair provider route settings");
    window.update(|_, cx| {
        settings.update(cx, |view, cx| view.provider_profiles.reload_profiles(cx));
    });
    window.update(|_, cx| {
        let profiles = &settings.read(cx).provider_profiles;
        assert!(
            profiles.load_error.is_none(),
            "an explicit retry clears the repaired profile-read error"
        );
        assert!(
            !profiles.rows.is_empty(),
            "the repaired retry rebuilds provider connection rows"
        );
    });

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn adding_subscription_rebuilds_provider_connection_rows(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;

    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.provider_profiles.route_management.add_subscription(
                AuthProvider::OpenAi,
                window,
                cx,
            );
        });
    });
    wait_for_route_management_state(
        &mut window,
        &settings,
        "a saved subscription appears as a provider connection row",
        |view| {
            view.provider_profiles
                .rows
                .iter()
                .any(|row| row.option.provider == AuthProvider::OpenAi)
        },
    )
    .await;

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn project_change_refreshes_the_active_hooks_page(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let project = crate::runtime_data::test_support::create_host_project(&host);

    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.select_page(SettingsPage::Hooks, cx);
            view.enter(cx);
            view.set_project_context(Some((project.project(), "Test project".to_owned())), cx);
        });
    });
    window.update(|_, cx| {
        assert!(
            settings.read(cx).hooks_task.is_some(),
            "changing projects starts the active page's project-scoped hooks read"
        );
    });
    window
        .real_condition_for(
            &settings,
            Duration::from_secs(30),
            "project hooks load after the project changes",
            |view, _| view.hooks.is_some(),
        )
        .await;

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
    let keystroke = crate::keymap::parse_chord(key).expect("valid button activation key");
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

fn close_provider_chooser_with_escape(window: &mut VisualTestContext) {
    window.simulate_keystrokes("escape");
    // `on_close` runs once the exit animation has finished.
    window
        .executor()
        .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let dialog_open = window.update(gpui_component::WindowExt::has_active_dialog);
    assert!(!dialog_open, "Escape closes the provider chooser");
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
            let keystroke = crate::keymap::parse_chord("enter").unwrap();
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
    // The toast layer re-arms a 50ms timer after each tick, so step the clock past expiry.
    for _ in 0..200 {
        clock.advance_clock(std::time::Duration::from_millis(50));
        window.run_until_parked();
    }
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
    let opening = test_cx.update(|cx| {
        gpui_kit::open_window(gpui::WindowOptions::default(), cx, move |window, cx| {
            let settings = cx.new(|cx| SettingsView::new(window, cx));
            settings.update(cx, |view, cx| view.set_runtime_state(Some(data), false, cx));
            settings
        })
    });
    let (window_handle, settings) = test_cx
        .foreground_executor()
        .block_test(opening)
        .expect("Providers Settings window opens");
    let window = VisualTestContext::from_window(window_handle, test_cx);
    (settings, window)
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
