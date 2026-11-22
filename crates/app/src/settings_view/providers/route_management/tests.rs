use crate::settings_view::SettingsView;
use gpui::{
    AppContext, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext, px,
};
use hull_runtime::ProviderRouteCredentialMode;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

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

    window
        .condition(&settings, |view, _| {
            !view.provider_profiles.route_management.is_loading()
        })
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
async fn partial_recovery_survives_reopen_cancel_and_manual_refresh(test_cx: &mut TestAppContext) {
    run_recovery_scenario(test_cx, PendingRecovery::Partial).await;
}

#[gpui::test]
async fn uncertain_add_recovery_survives_reopen_cancel_and_manual_refresh(
    test_cx: &mut TestAppContext,
) {
    run_recovery_scenario(test_cx, PendingRecovery::Unknown).await;
}

#[gpui::test]
async fn canceling_provider_setup_does_not_persist_a_route(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let before = route_snapshot(&settings, &mut window);

    click_label(&mut window, "Add provider");
    click_label(&mut window, "OpenAI. Connect with an API key");
    set_synthetic_api_key(&mut window, &settings);
    click_label(&mut window, "Cancel");
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.flow.is_none()
        })
        .await;

    assert_eq!(
        route_snapshot(&settings, &mut window),
        before,
        "cancel does not persist a route"
    );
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
    click_label(&mut window, "Add provider");
    let labels = rendered_labels(&mut window);
    assert!(
        labels.iter().any(|label| label == "Cancel"),
        "pointer activation opens the configured dialog footer"
    );
    click_label(&mut window, "OpenAI. Connect with an API key");
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.flow.is_some()
        })
        .await;
    set_synthetic_api_key(&mut window, &settings);
    click_label(&mut window, "Cancel");
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.flow.is_none()
        })
        .await;

    click_label(&mut window, "Add provider");
    click_label(&mut window, "OpenAI. Connect with an API key");
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.flow.is_some()
        })
        .await;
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
    click_label(&mut window, "Cancel");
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
    test_cx.update(crate::theme::init_test_app);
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
    let (endpoint, server) = model_list_server();
    let (settings, mut window) = open_provider_settings(test_cx, data);
    assert!(
        route_path.exists(),
        "opening Providers initializes default routes"
    );
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.is_loaded()
        })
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
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.flow.is_some()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Model: Find models first"),
        "empty model lists prompt for discovery"
    );

    click_label(&mut window, "Find models");
    let blank_form_state = window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .map(|flow| {
                    (
                        flow.server_url.read(cx).value().to_owned(),
                        flow.previewing,
                        flow.preview.is_some(),
                        flow.message,
                    )
                })
        })
    });
    assert!(
        blank_form_state
            .as_ref()
            .is_some_and(|(server_url, previewing, has_preview, message)| {
                server_url.is_empty() && !previewing && !has_preview && message.is_none()
            }),
        "blank inputs cannot start discovery: {blank_form_state:?}"
    );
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
    click_label(&mut window, "Find models");
    let preview_start = window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            let flow = view
                .provider_profiles
                .route_management
                .flow
                .as_ref()
                .expect("compatible provider setup remains open");
            (
                flow.server_url.read(cx).value().to_owned(),
                flow.previewing,
                flow.preview.is_some(),
                flow.message,
            )
        })
    });
    assert!(
        preview_start.1 || preview_start.2 || preview_start.3.is_some(),
        "Find models action starts or reports a check: {preview_start:?}"
    );

    window
        .condition(&settings, |view, _| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .is_some_and(|flow| !flow.previewing && flow.preview.is_some())
        })
        .await;
    assert!(
        rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Model: Select a model"),
        "discovered models prompt for a selection"
    );
    let (revision, completeness) = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            let route_management = &view.provider_profiles.route_management;
            let flow = route_management.flow.as_ref().expect("setup remains open");
            let preview = flow.preview.as_ref().expect("model preview completed");
            assert_eq!(preview.model_ids, ["model-a", "model-b"]);
            assert_eq!(
                preview.source_revision,
                route_management.snapshot.as_ref().unwrap().revision
            );
            (preview.source_revision.clone(), preview.completeness)
        })
    });
    assert_eq!(
        completeness,
        hull_runtime::ModelListCompleteness::Incomplete
    );
    server.join().expect("local model endpoint completes");

    click_label(&mut window, "Model: Select a model");
    click_label(&mut window, "model-a");
    window
        .condition(&settings, |view, _| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .is_some_and(|flow| flow.selected_model_id.as_deref() == Some("model-a"))
        })
        .await;
    assert!(
        rendered_labels(&mut window)
            .iter()
            .any(|label| label == "Model: model-a"),
        "selected model is shown in the selector"
    );
    click_label(&mut window, "Add provider with selected model");

    window
        .condition(&settings, |view, _| {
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
        })
        .await;
    assert!(
        !window.update(gpui_component::WindowExt::has_active_dialog),
        "successful add closes the setup dialog"
    );
    let (added_revision, added_default) = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            let route_management = &view.provider_profiles.route_management;
            let revision = route_management
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.revision.clone())
                .expect("added route snapshot has a source revision");
            let default = route_management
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
                .expect("default route remains configured");
            (revision, default)
        })
    });
    assert_ne!(Some(added_revision), revision);
    assert_eq!(
        added_default, initial_default,
        "adding a route preserves the default"
    );

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn invalid_loopback_url_reports_model_discovery_error(test_cx: &mut TestAppContext) {
    let (_root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    click_label(&mut window, "Add provider");
    click_label(
        &mut window,
        "OpenAI-compatible. Local servers and compatible APIs",
    );
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.flow.is_some()
        })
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
                input.set_value("http://127.0.0.1:0".to_owned(), window, cx);
            });
        });
    });

    click_label(&mut window, "Find models");
    window
        .condition(&settings, |view, _| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .is_some_and(|flow| !flow.previewing && flow.message_is_error)
        })
        .await;
    let (message, message_is_error, has_preview) = window.update(|_, cx| {
        settings.update(cx, |view, _| {
            view.provider_profiles
                .route_management
                .flow
                .as_ref()
                .map(|flow| (flow.message, flow.message_is_error, flow.preview.is_some()))
                .expect("compatible-provider setup remains open")
        })
    });
    assert_eq!(
        message,
        Some("Could not check models. Review the server URL and API key.")
    );
    assert!(message_is_error);
    assert!(
        !has_preview,
        "invalid endpoint does not produce model results"
    );

    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

fn cancel_provider_setup(window: &mut VisualTestContext) {
    click_label(window, "Add provider");
    click_label(window, "OpenAI. Connect with an API key");
    click_label(window, "Cancel");
}

async fn reopen_provider_settings(
    settings: &gpui::Entity<SettingsView>,
    data: &crate::runtime_data::RuntimeHostData,
    window: &mut VisualTestContext,
) {
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_state(Some(data.clone()), false, cx)
        });
    });
    window
        .condition(settings, |view, _| {
            view.provider_profiles.route_management.is_loaded()
                && !view.provider_profiles.route_management.is_loading()
        })
        .await;
}

#[derive(Clone, Copy)]
enum PendingRecovery {
    Partial,
    Unknown,
}

impl PendingRecovery {
    fn message(self) -> &'static str {
        match self {
            Self::Partial => "Provider was saved, but Runtime routes were not refreshed.",
            Self::Unknown => {
                "Add status is uncertain. Review the refreshed list before trying again."
            }
        }
    }
}

async fn run_recovery_scenario(test_cx: &mut TestAppContext, recovery: PendingRecovery) {
    let (root, mut host, settings, mut window) = fresh_provider_settings(test_cx).await;
    let data = host.data();
    let (events, _subscription) = subscribe_provider_changes(test_cx, &settings);
    let persisted = saved_openrouter_snapshot(&root, &data).await;
    apply_pending_recovery(&settings, &mut window, &persisted, recovery);
    window
        .condition(&settings, |view, _| {
            let routes = &view.provider_profiles.route_management;
            !routes.is_loading()
                && routes
                    .recovery_notice
                    .is_some_and(|notice| notice.message == recovery.message())
        })
        .await;
    assert_eq!(events.load(Ordering::SeqCst), 0);
    reopen_provider_settings(&settings, &data, &mut window).await;
    assert_refresh_action_visible(&mut window);
    cancel_provider_setup(&mut window);
    assert_refresh_action_visible(&mut window);
    reopen_provider_settings(&settings, &data, &mut window).await;
    assert_refresh_action_visible(&mut window);
    refresh_routes_and_verify(&settings, &mut window, &events, &persisted).await;
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

fn subscribe_provider_changes(
    test_cx: &mut TestAppContext,
    settings: &gpui::Entity<SettingsView>,
) -> (Arc<AtomicUsize>, gpui::Subscription) {
    let events = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&events);
    let subscription = test_cx.update(|cx| {
        cx.subscribe(
            settings,
            move |_, event: &crate::settings_view::SettingsEvent, _| {
                if matches!(event, crate::settings_view::SettingsEvent::ProviderChanged) {
                    observed.fetch_add(1, Ordering::SeqCst);
                }
            },
        )
    });
    (events, subscription)
}

async fn saved_openrouter_snapshot(
    root: &tempfile::TempDir,
    data: &crate::runtime_data::RuntimeHostData,
) -> hull_runtime::ProviderRouteSnapshot {
    append_openrouter_route(root.path());
    hull_runtime::load_host_provider_routes(root.path()).expect("saved route is valid");
    data.provider_route_snapshot()
        .await
        .expect("saved route snapshot loads")
}

fn apply_pending_recovery(
    settings: &gpui::Entity<SettingsView>,
    window: &mut VisualTestContext,
    persisted: &hull_runtime::ProviderRouteSnapshot,
    recovery: PendingRecovery,
) {
    let result = match recovery {
        PendingRecovery::Partial => hull_runtime::ProviderRouteAddOutcome::Partial {
            snapshot: persisted.clone(),
        },
        PendingRecovery::Unknown => hull_runtime::ProviderRouteAddOutcome::Unknown {
            current_revision: None,
        },
    };
    window.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.provider_profiles
                .route_management
                .apply_add_result(Ok(result), cx);
        });
    });
}

fn assert_refresh_action_visible(window: &mut VisualTestContext) {
    assert!(
        rendered_labels(window)
            .iter()
            .any(|label| label == "Refresh routes")
    );
}

async fn refresh_routes_and_verify(
    settings: &gpui::Entity<SettingsView>,
    window: &mut VisualTestContext,
    events: &Arc<AtomicUsize>,
    persisted: &hull_runtime::ProviderRouteSnapshot,
) {
    click_label(window, "Refresh routes");
    window
        .condition(settings, |view, _| {
            let routes = &view.provider_profiles.route_management;
            routes.recovery_notice.is_none()
                && routes
                    .notice
                    .is_some_and(|notice| notice.message == "Provider routes refreshed.")
        })
        .await;
    assert_eq!(events.load(Ordering::SeqCst), 1);
    assert_eq!(route_snapshot(settings, window), *persisted);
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
    window
        .condition(&settings, |view, _| {
            view.provider_profiles.route_management.is_loaded()
        })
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

fn model_list_server() -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local model endpoint");
    let endpoint = format!(
        "http://{}/v1",
        listener.local_addr().expect("endpoint address")
    );
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("preview request reaches server");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set local request timeout");
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let count = socket.read(&mut buffer).expect("read preview request");
            assert_ne!(count, 0, "preview request ends before headers");
            request.extend_from_slice(&buffer[..count]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        assert!(String::from_utf8_lossy(&request).starts_with("GET /v1/models HTTP/1.1"));
        let body = r#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
            .expect("write model response");
        socket.flush().expect("flush model response");
    });
    (endpoint, server)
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
