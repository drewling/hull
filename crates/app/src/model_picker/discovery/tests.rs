use std::{
    cell::Cell,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{AppContext, TestAppContext};

use futures_util::FutureExt as _;
use hull_runtime::{RouteId, RouteModelDiscovery};

use super::super::{DiscoveredModel, ModelCatalogSource, ModelPicker};
use super::{DiscoveryStatus, discovery_status, list_routes_until};
use crate::runtime_data::RuntimeModelData;

#[gpui::test]
fn failed_pending_model_still_allows_live_choices(cx: &mut TestAppContext) {
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let route = route("openai:current");
    let settings = hull_runtime::HostProviderRouteSettings {
        route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
            id: route.clone(),
            enabled: true,
            provider_id: "openai".to_owned(),
            credential_route: None,
            model: "gpt-current".to_owned(),
            provider_name: "OpenAI",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: true,
            has_credential_metadata: false,
        }],
        ..Default::default()
    };
    let seat = hull_core::SeatId::new();
    let selection = hull_runtime::SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: None,
            seat,
            revision: 1,
            current: Some(hull_core::SeatModelRoute {
                route_id: route.as_str().to_owned(),
            }),
            pending: Some(hull_core::SeatModelRoute {
                route_id: "failed-route".to_owned(),
            }),
            pending_failed: true,
        },
        route_settings: Some(settings.clone()),
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: route.clone(),
            provider_id: "openai".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "gpt-current".to_owned(),
        },
        pending_route: None,
    };
    let picker = cx.update(|cx| {
        cx.new(|_| {
            ModelPicker::new(RuntimeModelData::new(
                data.host_data(),
                Some(data.project()),
            ))
        })
    });
    picker.update(cx, |picker, cx| {
        picker.include_catalog = true;
        assert!(super::install_selection(picker, &selection, Ok(settings)));
        picker.discovered_models = vec![discovered(route.clone(), "gpt-new")];
        let choices = picker.choices();
        assert!(choices.iter().any(|choice| matches!(
            &choice.target,
            Some(crate::composer_pill::ModelChoiceTarget::Catalog { model, .. }) if model == "gpt-new"
        )));
        assert!(picker.menu_status().is_some());
        picker.discovered_models[0].source = ModelCatalogSource::BuiltIn;
        picker.status = Some("Fetch failed · Built-in models".to_owned());
        let Some(crate::composer_pill::ModelMenuNotice::PendingModelFailed(Some(message))) =
            picker.menu_status()
        else {
            panic!("failed selection and fallback remain visible");
        };
        assert!(message.contains("Couldn’t apply"));
        assert!(message.contains("Fetch failed · Built-in models"));
        cx.notify();
    });
}

type Listing =
    Pin<Box<dyn Future<Output = Result<hull_runtime::IdentifiedRouteModelDiscovery, String>>>>;
type Budget = Pin<Box<dyn Future<Output = ()>>>;

fn route(id: &str) -> RouteId {
    RouteId::from(id)
}

fn discovered(route_id: RouteId, id: &str) -> DiscoveredModel {
    DiscoveredModel {
        route_id,
        model: hull_runtime::ProviderModel {
            supported_efforts: Vec::new(),
            id: id.to_owned(),
            display_name: None,
            context_window_tokens: None,
            max_output_tokens: None,
            pricing: None,
        },
        source: ModelCatalogSource::Live,
    }
}

fn discovered_ids(models: &[DiscoveredModel]) -> Vec<(RouteId, String)> {
    models
        .iter()
        .map(|model| (model.route_id.clone(), model.model.id.clone()))
        .collect()
}

impl PartialEq<(RouteId, String)> for DiscoveredModel {
    fn eq(&self, other: &(RouteId, String)) -> bool {
        self.route_id == other.0 && self.model.id == other.1
    }
}

fn identified(outcome: RouteModelDiscovery) -> hull_runtime::IdentifiedRouteModelDiscovery {
    hull_runtime::IdentifiedRouteModelDiscovery {
        identity: None,
        outcome,
        built_in: false,
        cached: false,
        authentication_required: false,
        credential_denied: false,
        refused: false,
    }
}

fn identity(id: &str) -> hull_runtime::CatalogRequestIdentity {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = hull_runtime::ProviderId::from("test-provider");
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_with_providers(
            root.path(),
            vec![hull_runtime::Route::new(
                route(id),
                provider.clone(),
                "https://example.invalid",
                "test",
                None,
            )],
            vec![hull_runtime::ProviderRegistration {
                id: provider,
                name: "test".into(),
                adapter: Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![])),
            }],
        ))
        .unwrap();
    let identity = runtime
        .catalog_request_identity(&route(id))
        .unwrap()
        .unwrap();
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    identity
}

fn models(list: &[&str]) -> Listing {
    let models = list
        .iter()
        .map(|id| hull_runtime::ProviderModel {
            supported_efforts: Vec::new(),
            id: (*id).to_owned(),
            display_name: None,
            context_window_tokens: None,
            max_output_tokens: None,
            pricing: None,
        })
        .collect();
    Box::pin(async move { Ok(identified(RouteModelDiscovery::Complete { models })) })
}

fn incomplete_models(list: &[&str]) -> Listing {
    let models = list
        .iter()
        .map(|id| hull_runtime::ProviderModel {
            supported_efforts: Vec::new(),
            id: (*id).to_owned(),
            display_name: None,
            context_window_tokens: None,
            max_output_tokens: None,
            pricing: None,
        })
        .collect();
    Box::pin(async move { Ok(identified(RouteModelDiscovery::Incomplete { models })) })
}

fn failed_models() -> Listing {
    Box::pin(async {
        Ok(identified(RouteModelDiscovery::Failed {
            reason: "provider details must not reach the UI".to_owned(),
            retryable: true,
        }))
    })
}

fn never() -> Listing {
    Box::pin(futures_util::future::pending())
}

fn budget_never() -> Budget {
    Box::pin(futures_util::future::pending())
}

fn budget_ready() -> Budget {
    Box::pin(futures_util::future::ready(()))
}

/// Runs the listing to completion with every future already decided, so no waiting is needed.
fn run(
    routes: &[RouteId],
    list: impl FnMut(RouteId) -> Listing,
    budget: impl FnMut() -> Budget,
    cancelled: bool,
) -> (Vec<(RouteId, String)>, Result<DiscoveryStatus, ()>) {
    let (models, status, _, _, _) = list_routes_until(routes, list, budget, move || cancelled)
        .now_or_never()
        .expect("every route and budget is decided synchronously in these tests");
    (discovered_ids(&models), status)
}

#[test]
fn completed_and_failed_routes_keep_successes_and_hide_failure_details() {
    let routes = [route("a"), route("b")];
    let (found, status) = run(
        &routes,
        |id| {
            if id.as_str() == "a" {
                models(&["m1", "m2"])
            } else {
                failed_models()
            }
        },
        budget_never,
        false,
    );
    assert_eq!(
        found,
        vec![(route("a"), "m1".to_owned()), (route("a"), "m2".to_owned())]
    );
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert_eq!(
        discovery_status(status),
        Some(super::super::MODEL_DISCOVERY_FAILED)
    );
}

#[test]
fn retry_lists_only_retryable_routes_after_a_mixed_failure() {
    let routes = [route("healthy"), route("denied"), route("temporary")];
    let (found, status, retry, completed, denied) = list_routes_until(
        &routes,
        |id| match id.as_str() {
            "healthy" => models(&["m1"]),
            "denied" => Box::pin(async {
                Ok(identified(RouteModelDiscovery::Failed {
                    reason: "refused".to_owned(),
                    retryable: false,
                }))
            }),
            _ => failed_models(),
        },
        budget_never,
        || false,
    )
    .now_or_never()
    .expect("synthetic discovery completes");
    assert_eq!(found, vec![(route("healthy"), "m1".to_owned())]);
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert_eq!(retry, vec![route("temporary")]);
    assert_eq!(completed, vec![route("healthy")]);
    assert_eq!(denied, vec![route("denied")]);
    let calls = std::cell::RefCell::new(Vec::new());
    let (_, status, _, _, _) = list_routes_until(
        &retry,
        |id| {
            calls.borrow_mut().push(id);
            models(&["m2"])
        },
        budget_never,
        || false,
    )
    .now_or_never()
    .expect("synthetic retry completes");
    assert_eq!(status, Ok(DiscoveryStatus::Complete));
    assert_eq!(*calls.borrow(), vec![route("temporary")]);
}

#[test]
fn denied_only_route_has_no_retry_target() {
    let (_, status, retry, _, denied) = list_routes_until(
        &[route("denied")],
        |_| {
            Box::pin(async {
                Ok(identified(RouteModelDiscovery::Failed {
                    reason: "refused".to_owned(),
                    retryable: false,
                }))
            })
        },
        budget_never,
        || false,
    )
    .now_or_never()
    .expect("synthetic discovery completes");
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert!(retry.is_empty());
    assert_eq!(denied, vec![route("denied")]);
}

#[test]
fn credential_denial_discards_fallback_payload_without_retry() {
    let denied_route = route("denied");
    let mut result = identified(RouteModelDiscovery::Complete {
        models: vec![hull_runtime::ProviderModel {
            supported_efforts: Vec::new(),
            id: "fallback-model".to_owned(),
            display_name: None,
            context_window_tokens: None,
            max_output_tokens: None,
            pricing: None,
        }],
    });
    result.built_in = true;
    result.credential_denied = true;
    let (models, status, retry, completed, denied) = list_routes_until(
        std::slice::from_ref(&denied_route),
        |_| {
            let result = result.clone();
            Box::pin(async move { Ok(result) })
        },
        budget_never,
        || false,
    )
    .now_or_never()
    .expect("synthetic discovery completes");
    assert!(models.is_empty());
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert!(retry.is_empty());
    assert!(completed.is_empty());
    assert_eq!(denied, vec![denied_route]);
}

#[test]
fn incomplete_route_keeps_returned_models_without_an_error() {
    let routes = [route("a")];
    let (found, status) = run(&routes, |_| incomplete_models(&["m1"]), budget_never, false);
    assert_eq!(found, vec![(route("a"), "m1".to_owned())]);
    assert_eq!(status, Ok(DiscoveryStatus::Incomplete));
    assert_eq!(discovery_status(status), None);
}

#[test]
fn runtime_errors_report_only_the_fixed_failure_status() {
    let routes = [route("a")];
    let (found, status) = run(
        &routes,
        |_| Box::pin(async { Err("private runtime details".to_owned()) }),
        budget_never,
        false,
    );
    assert!(found.is_empty());
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert_eq!(
        discovery_status(status),
        Some(super::super::MODEL_DISCOVERY_FAILED)
    );
}

#[test]
fn a_timeout_keeps_the_routes_that_finished_before_it() {
    let routes = [route("a"), route("b")];
    // The first route's wait is undecided and the second route's budget has already run out.
    let calls = Cell::new(0);
    let (found, status) = run(
        &routes,
        |id| {
            if id.as_str() == "a" {
                models(&["m1"])
            } else {
                never()
            }
        },
        || {
            let call = calls.get();
            calls.set(call + 1);
            if call == 0 {
                budget_never()
            } else {
                budget_ready()
            }
        },
        false,
    );
    assert_eq!(found, vec![(route("a"), "m1".to_owned())]);
    assert_eq!(status, Err(()));
    assert_eq!(
        discovery_status(status),
        Some(super::super::MODEL_DISCOVERY_FAILED)
    );
}

#[test]
fn a_cancelled_listing_starts_no_route() {
    let routes = [route("a")];
    let (found, status) = run(&routes, |_| models(&["m1"]), budget_never, true);
    assert!(found.is_empty());
    assert_eq!(status, Ok(DiscoveryStatus::Complete));
}

#[gpui::test]
async fn synthetic_builtin_fallback_stays_visible_beside_a_saved_model_without_keychain(
    test_cx: &mut TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let route = route("openai:standard");
    let provider = hull_runtime::ProviderId::from("openai");
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_with_providers(
            root.path(),
            vec![hull_runtime::Route::new(
                route.clone(),
                provider.clone(),
                "https://example.invalid/v1",
                "saved-older-model",
                None,
            )],
            vec![hull_runtime::ProviderRegistration {
                id: provider.clone(),
                name: "OpenAI".to_owned(),
                adapter: Arc::new(
                    hull_runtime::testing::ScriptedProvider::new(vec![]).with_model_list_error(
                        hull_runtime::ProviderError::HttpResponse {
                            status: 403,
                            message: None,
                            source: Box::new(hull_runtime::ProviderError::with_source(
                                hull_runtime::FailureKind::Other,
                                std::io::Error::other("fixture"),
                            )),
                        },
                    ),
                ),
            }],
        ))
        .unwrap();
    let project = hull_core::ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    let model_data = RuntimeModelData::new(data.host_data(), Some(project));
    let refusal = model_data
        .discover_route_models(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(refusal.refused);
    assert!(!refusal.built_in);
    let identified = hull_runtime::IdentifiedRouteModelDiscovery {
        identity: refusal.identity,
        outcome: RouteModelDiscovery::Incomplete {
            models: hull_runtime::catalog_models("openai")
                .into_iter()
                .map(|model| hull_runtime::ProviderModel {
                    supported_efforts: Vec::new(),
                    id: model.id.to_owned(),
                    display_name: None,
                    context_window_tokens: Some(model.context_window_tokens),
                    max_output_tokens: Some(model.max_output_tokens),
                    pricing: None,
                })
                .collect(),
        },
        built_in: true,
        cached: false,
        authentication_required: false,
        credential_denied: false,
        refused: true,
    };
    assert!(matches!(
        &identified.outcome,
        RouteModelDiscovery::Incomplete { models } if !models.is_empty()
    ));
    let identity = identified.identity.clone().expect("catalog identity");
    let settings = hull_runtime::HostProviderRouteSettings {
        default_route: Some(route.clone()),
        route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
            id: route.clone(),
            enabled: true,
            provider_id: provider.as_str().to_owned(),
            credential_route: None,
            model: "saved-older-model".to_owned(),
            provider_name: "OpenAI",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: true,
            has_credential_metadata: false,
        }],
        ..Default::default()
    };
    let seat = hull_core::SeatId::new();
    let selection = hull_runtime::SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: Some(project),
            seat,
            revision: 1,
            current: Some(hull_core::SeatModelRoute {
                route_id: route.as_str().to_owned(),
            }),
            pending: None,
            pending_failed: false,
        },
        route_settings: Some(settings.clone()),
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: route.clone(),
            provider_id: provider.as_str().to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "saved-older-model".to_owned(),
        },
        pending_route: None,
    };
    let picker = test_cx.update(|cx| cx.new(|_| ModelPicker::new(model_data.clone())));
    let cancellation = tokio_util::sync::CancellationToken::new();
    let request = super::ReloadRequest {
        data: model_data,
        seat,
        discover_models: true,
        discovery_routes: vec![route.clone()],
        route_cancellations: vec![(route.clone(), cancellation.child_token())],
        request_cancellation: cancellation.child_token(),
        discovery_cancellation: cancellation,
        window: None,
    };
    let result = list_routes_until(
        std::slice::from_ref(&route),
        |_| {
            let identified = identified.clone();
            Box::pin(async move { Ok(identified) })
        },
        budget_never,
        || false,
    )
    .await;
    picker.update(test_cx, |picker, cx| {
        picker.open = true;
        picker.status = None;
        picker.selection = Some(selection);
        picker.settings = Some(settings);
        picker.seat = Some(seat);
        picker.include_catalog = true;
        super::update_discovered_models(
            picker,
            &request,
            result,
            vec![(
                route.clone(),
                identity.clone(),
                if identified.credential_denied {
                    Some(super::RouteDiscoveryDenial::Credential)
                } else if identified.refused {
                    Some(super::RouteDiscoveryDenial::Provider)
                } else {
                    None
                },
            )],
            None,
            cx,
        );
        let choices = picker.choices();
        assert!(choices.iter().any(|choice| {
            choice
                .tags
                .contains(&crate::composer_pill::ModelTag::BuiltIn)
        }));
        let saved = choices
            .iter()
            .find(|choice| choice.label == "Saved Older Model")
            .expect("saved older configured model");
        assert!(saved.selected);
        assert_eq!(
            picker.menu_status(),
            Some(crate::composer_pill::ModelMenuNotice::Text(
                "Access denied · Built-in models".to_owned()
            ))
        );
        assert!(picker.discovery_retry_routes.is_empty());
        assert!(
            picker
                .discovery_denied_routes
                .iter()
                .any(|(id, _)| id == &route)
        );
        assert!(!choices.iter().any(|choice| matches!(
            choice.target,
            Some(crate::composer_pill::ModelChoiceTarget::RetryDiscovery(_))
        )));
    });
    let mut credential_denied = identified.clone();
    credential_denied.credential_denied = true;
    credential_denied.refused = false;
    let result = list_routes_until(
        std::slice::from_ref(&route),
        |_| {
            let identified = credential_denied.clone();
            Box::pin(async move { Ok(identified) })
        },
        budget_never,
        || false,
    )
    .await;
    picker.update(test_cx, |picker, cx| {
        super::update_discovered_models(
            picker,
            &request,
            result,
            vec![(
                route.clone(),
                identity,
                Some(super::RouteDiscoveryDenial::Credential),
            )],
            None,
            cx,
        );
        let choices = picker.choices();
        assert!(
            choices
                .iter()
                .any(|choice| { choice.label == "Saved Older Model" && choice.selected })
        );
        assert!(!choices.iter().any(|choice| {
            choice
                .tags
                .contains(&crate::composer_pill::ModelTag::BuiltIn)
        }));
        assert_eq!(
            picker.menu_status(),
            Some(crate::composer_pill::ModelMenuNotice::Text(
                "macOS denied access to a saved provider credential.".to_owned()
            ))
        );
        assert!(picker.discovery_retry_routes.is_empty());
        assert!(picker.discovery_reopen_routes.is_empty());
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn picker_reopen_replaces_incomplete_catalog_with_complete_live_results(
    test_cx: &mut TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    test_cx.executor().allow_parking();
    crate::theme::prepare_test_app_context(test_cx);
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for body in [
            r#"{"data":[{"id":"model-a"},{"id":"obsolete"}]}"#,
            r#"{"data":[{"id":"model-a"},{"id":"new-model"}],"has_more":false}"#,
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut chunk = [0; 4096];
            let mut request = Vec::new();
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&chunk[..count]);
            }
            assert!(request.starts_with(b"GET /v1/models "));
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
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
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(
            project_data.project(),
            seat,
            "Worker".into(),
            "worker".into(),
        ))
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Test project",
        root.path().to_path_buf(),
    );
    let picker = test_cx.update(|cx| {
        let data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(data))
    });
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|_| gpui::EmptyView);
        gpui_kit::base::Root::new(view, window, cx)
    });
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.seat = Some(seat);
            picker.include_catalog = true;
            picker.set_open(true, window, cx);
        })
    });
    window
        .real_condition_for(
            &picker,
            Duration::from_secs(5),
            "initial picker catalog",
            |picker, _| {
                !picker.loading
                    && picker
                        .discovered_models
                        .iter()
                        .any(|model| model.model.id == "obsolete")
            },
        )
        .await;
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            assert!(
                picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == "Obsolete")
            );
            picker.set_open(false, window, cx);
            picker.set_open(true, window, cx);
        })
    });
    window
        .real_condition_for(
            &picker,
            Duration::from_secs(5),
            "replacement picker catalog",
            |picker, _| {
                !picker.loading
                    && picker
                        .discovered_models
                        .iter()
                        .any(|model| model.model.id == "new-model")
            },
        )
        .await;
    window.update(|_, cx| {
        picker.update(cx, |picker, _| {
            let choices = picker.choices();
            assert!(choices.iter().any(|choice| choice.label == "New Model"));
            assert!(!choices.iter().any(|choice| choice.label == "Obsolete"));
            assert!(choices.iter().any(|choice| choice.label == "Model A"));
        })
    });
    server.join().unwrap();
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn refreshing_keeps_cached_models_visible(test_cx: &mut TestAppContext) {
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let route = RouteId::from("openai:standard");
    let picker = test_cx.update(|cx| {
        let model_data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(model_data))
    });
    picker.update(test_cx, |picker, cx| {
        picker.seat = Some(hull_core::SeatId::new());
        picker.include_catalog = true;
        picker.discovered_models = vec![discovered(route.clone(), "gpt-6")];
        picker.reload_selection(true, None, None, cx);
        picker.settings = Some(hull_runtime::HostProviderRouteSettings {
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                id: route,
                enabled: true,
                provider_id: "openai".to_owned(),
                credential_route: None,
                model: "gpt-5".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: true,
                has_credential_metadata: true,
            }],
            ..Default::default()
        });
        assert!(
            picker
                .choices()
                .iter()
                .any(|choice| choice.label == "GPT-6")
        );
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn discovery_failure_keeps_partial_models_and_retry_reloads(test_cx: &mut TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let picker = test_cx.update(|cx| {
        let model_data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(model_data))
    });
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|_| gpui::EmptyView);
        gpui_kit::base::Root::new(view, window, cx)
    });
    let cancellation = tokio_util::sync::CancellationToken::new();
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.open = true;
            picker.status = None;
            let seat = hull_core::SeatId::new();
            picker.seat = Some(seat);
            let request = super::ReloadRequest {
                data: picker.data.clone(),
                seat,
                discover_models: true,
                discovery_routes: vec![route("a")],
                route_cancellations: vec![(route("a"), cancellation.child_token())],
                request_cancellation: cancellation.child_token(),
                discovery_cancellation: cancellation.clone(),
                window: Some(window.window_handle()),
            };
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![discovered(route("a"), "partial")],
                    Ok(DiscoveryStatus::Incomplete),
                    vec![],
                    vec![route("a")],
                    vec![],
                ),
                vec![],
                Some(window),
                cx,
            );
            assert_eq!(
                picker.menu_status(),
                Some(crate::composer_pill::ModelMenuNotice::Text(
                    "This endpoint did not confirm the model list is complete.".to_owned()
                ))
            );
            assert!(picker.discovery_error.is_none());
            assert!(!picker.choices().iter().any(|choice| {
                matches!(
                    choice.target,
                    Some(crate::composer_pill::ModelChoiceTarget::RetryDiscovery(_))
                )
            }));
            assert_eq!(
                picker.discovered_models,
                vec![(route("a"), "partial".to_owned())]
            );
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![discovered(route("a"), "partial")],
                    Ok(DiscoveryStatus::Incomplete),
                    vec![],
                    vec![route("a")],
                    vec![],
                ),
                vec![],
                None,
                cx,
            );
            assert_eq!(
                picker.status.as_deref(),
                Some("This endpoint did not confirm the model list is complete.")
            );
            assert!(picker.discovery_error.is_none());
            assert_eq!(
                picker.discovered_models,
                vec![(route("a"), "partial".to_owned())]
            );
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![discovered(route("a"), "partial")],
                    Ok(DiscoveryStatus::Failed),
                    vec![],
                    vec![],
                    vec![],
                ),
                vec![],
                Some(window),
                cx,
            );
            assert!(!picker.can_retry_discovery(&cancellation));
            assert!(!picker.choices().iter().any(|choice| {
                matches!(
                    choice.target,
                    Some(crate::composer_pill::ModelChoiceTarget::RetryDiscovery(_))
                )
            }));
            picker.discovered_models.clear();
            let route = route("a");
            let mut fallback = identified(RouteModelDiscovery::Incomplete {
                models: vec![hull_runtime::ProviderModel {
                    supported_efforts: Vec::new(),
                    id: "fallback-model".to_owned(),
                    display_name: None,
                    context_window_tokens: None,
                    max_output_tokens: None,
                    pricing: None,
                }],
            });
            fallback.built_in = true;
            let (models, result, retry, completed, denied) = list_routes_until(
                std::slice::from_ref(&route),
                |_| {
                    let fallback = fallback.clone();
                    Box::pin(async move { Ok(fallback) })
                },
                budget_never,
                || false,
            )
            .now_or_never()
            .expect("synthetic fallback completes");
            super::update_discovered_models(
                picker,
                &request,
                (models, result, retry, completed, denied),
                vec![],
                Some(window),
                cx,
            );
            assert!(picker.discovered_models.iter().any(|model| {
                model.model.id == "fallback-model" && model.source == ModelCatalogSource::BuiltIn
            }));
            assert!(picker.status.is_none());
            assert!(picker.menu_status().is_none());
            assert!(picker.reload_task.is_none());
            assert!(picker.choices().iter().any(|choice| {
                choice.label == "Refresh models"
                    && matches!(
                        choice.target,
                        Some(crate::composer_pill::ModelChoiceTarget::RetryDiscovery(_))
                    )
            }));
        });
    });
    window.update(|window, cx| {
        let failure = picker.read(cx).discovery_error.as_ref().cloned();
        assert!(failure.is_some());
        if let Some(failure) = failure {
            picker.update(cx, |picker, cx| {
                picker.retry_discovery(&failure, window, cx)
            });
        }
        let picker = picker.read(cx);
        assert!(picker.discovery_error.is_none(), "Retry clears the failure");
        assert!(picker.reload_task.is_some(), "Retry starts a model reload");
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn reopening_during_and_after_retry_keeps_the_denial(test_cx: &mut TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let picker = test_cx.update(|cx| {
        let model_data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(model_data))
    });
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|_| gpui::EmptyView);
        gpui_kit::base::Root::new(view, window, cx)
    });
    let cancellation = tokio_util::sync::CancellationToken::new();
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.seat = Some(hull_core::SeatId::new());
            picker
                .discovery_denied_routes
                .push((route("denied"), identity("denied")));
            picker.discovery_cancellation = Some(cancellation.clone());
            picker.set_open(true, window, cx);
            assert!(
                !cancellation.is_cancelled(),
                "opening must not cancel the retry"
            );
            assert_eq!(picker.discovery_cancellation.as_ref(), Some(&cancellation));
            let request = super::ReloadRequest {
                data: picker.data.clone(),
                seat: picker.seat.expect("seat set"),
                discover_models: true,
                discovery_routes: vec![route("temporary")],
                route_cancellations: vec![(route("temporary"), cancellation.child_token())],
                request_cancellation: cancellation.child_token(),
                discovery_cancellation: cancellation.clone(),
                window: None,
            };
            picker.discovered_models = vec![discovered(route("healthy"), "cached")];
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![discovered(route("temporary"), "new")],
                    Ok(DiscoveryStatus::Complete),
                    vec![],
                    vec![route("temporary")],
                    vec![],
                ),
                vec![],
                None,
                cx,
            );
            picker.open = false;
            picker.set_open(true, window, cx);
            assert_eq!(picker.discovery_denied_routes.len(), 1);
            assert_eq!(picker.discovery_denied_routes[0].0, route("denied"));
            assert_eq!(
                picker.discovered_models,
                vec![
                    (route("healthy"), "cached".to_owned()),
                    (route("temporary"), "new".to_owned())
                ]
            );
            picker.open = false;
            picker.loading = true;
            picker.discovery_cancellation = None;
            picker.reload_task = None;
            picker.set_open(true, window, cx);
            assert!(
                picker.reload_task.is_some(),
                "opening during a selection-only read starts discovery"
            );
        });
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn stale_discovery_does_not_replace_cached_models(test_cx: &mut TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let picker = test_cx.update(|cx| {
        let data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(data))
    });
    let cancellation = tokio_util::sync::CancellationToken::new();
    let old_identity = identity("stale");
    picker.update(test_cx, |picker, cx| {
        picker.discovered_models = vec![discovered(route("healthy"), "cached")];
        let request = super::ReloadRequest {
            data: picker.data.clone(),
            seat: hull_core::SeatId::new(),
            discover_models: true,
            discovery_routes: vec![route("stale")],
            route_cancellations: vec![(route("stale"), cancellation.child_token())],
            request_cancellation: cancellation.child_token(),
            discovery_cancellation: cancellation.clone(),
            window: None,
        };
        super::update_discovered_models(
            picker,
            &request,
            (
                vec![discovered(route("stale"), "obsolete")],
                Ok(DiscoveryStatus::Complete),
                vec![],
                vec![route("stale")],
                vec![],
            ),
            vec![(route("stale"), old_identity, None)],
            None,
            cx,
        );
        assert_eq!(
            picker.discovered_models,
            vec![(route("healthy"), "cached".into())]
        );
        assert!(
            picker.discovery_retry_routes.is_empty(),
            "missing current identity must not dispatch"
        );
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn generic_auth_failure_is_not_retained_as_a_refusal(test_cx: &mut TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let picker = test_cx.update(|cx| {
        let data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(data))
    });
    let cancellation = tokio_util::sync::CancellationToken::new();
    picker.update(test_cx, |picker, cx| {
        let request = super::ReloadRequest {
            data: picker.data.clone(),
            seat: hull_core::SeatId::new(),
            discover_models: true,
            discovery_routes: vec![route("auth")],
            route_cancellations: vec![(route("auth"), cancellation.child_token())],
            request_cancellation: cancellation.child_token(),
            discovery_cancellation: cancellation.clone(),
            window: None,
        };
        super::update_discovered_models(
            picker,
            &request,
            (
                vec![],
                Ok(DiscoveryStatus::Failed),
                vec![],
                vec![],
                vec![route("auth")],
            ),
            vec![],
            None,
            cx,
        );
        assert!(
            picker.discovery_denied_routes.is_empty(),
            "non-refusal must not persist"
        );
        assert!(
            picker.discovery_retry_routes.is_empty(),
            "the failed attempt is not retryable"
        );
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn denied_reopen_requires_a_changed_available_identity(test_cx: &mut TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let write_route = |endpoint: &str| {
        let document = serde_json::json!({"default_route":"base","routes":[{
            "id":"base", "provider_id":"base-provider", "provider":"openai",
            "endpoint":endpoint, "model":"fixture"
        }, {
            "id":"other", "provider_id":"other-provider", "provider":"openai",
            "endpoint":"https://other.invalid/v1", "model":"fixture"
        }]});
        std::fs::write(
            root.path().join("provider-routes.json"),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
    };
    write_route("https://example.invalid/v1");
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let project = hull_core::ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test",
        root.path().to_owned(),
    );
    let identity = runtime
        .catalog_request_identity(&route("base"))
        .unwrap()
        .unwrap();
    let picker = test_cx.update(|cx| {
        let data = RuntimeModelData::new(data.host_data(), Some(project));
        cx.new(|_| ModelPicker::new(data))
    });
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|_| gpui::EmptyView);
        gpui_kit::base::Root::new(view, window, cx)
    });
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            let seat = hull_core::SeatId::new();
            picker.seat = Some(seat);
            let cancellation = tokio_util::sync::CancellationToken::new();
            let request = super::ReloadRequest {
                data: picker.data.clone(),
                seat,
                discover_models: true,
                discovery_routes: vec![route("base")],
                route_cancellations: vec![(route("base"), cancellation.child_token())],
                request_cancellation: cancellation.child_token(),
                discovery_cancellation: cancellation,
                window: Some(window.window_handle()),
            };
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![],
                    Ok(DiscoveryStatus::Failed),
                    vec![],
                    vec![],
                    vec![route("base")],
                ),
                vec![(route("base"), identity.clone(), None)],
                Some(window),
                cx,
            );
            assert!(picker.discovery_error.is_some());
            assert!(
                picker.discovery_retry_routes.is_empty(),
                "generic auth has no immediate Retry"
            );
            picker.discovery_retry_routes = vec![route("other")];
            picker.open = false;
            picker.set_open(true, window, cx);
            assert!(
                picker
                    .discovery_route_cancellations
                    .iter()
                    .any(|(id, _)| *id == route("base")),
                "generic auth permits a later reopen"
            );
            assert!(
                !picker
                    .discovery_route_cancellations
                    .iter()
                    .any(|(id, _)| *id == route("other")),
                "reopen must not resend a successful route"
            );
            picker.set_open(false, window, cx);
            picker.set_open(true, window, cx);
            assert!(
                picker.discovery_error.is_some(),
                "failure survives cancelled reopen"
            );
            assert!(
                picker
                    .discovery_route_cancellations
                    .iter()
                    .any(|(id, _)| *id == route("base"))
            );
            assert!(
                !picker
                    .discovery_route_cancellations
                    .iter()
                    .any(|(id, _)| *id == route("other")),
                "cancelled reopen must not dispatch the untouched retry route"
            );
            let cancellation = picker.discovery_cancellation.clone().unwrap();
            let reopen = super::ReloadRequest {
                data: picker.data.clone(),
                seat,
                discover_models: true,
                discovery_routes: vec![route("base")],
                route_cancellations: picker.discovery_route_cancellations.clone(),
                request_cancellation: cancellation.child_token(),
                discovery_cancellation: cancellation,
                window: Some(window.window_handle()),
            };
            super::update_discovered_models(
                picker,
                &reopen,
                (
                    vec![discovered(route("base"), "new")],
                    Ok(DiscoveryStatus::Complete),
                    vec![],
                    vec![route("base")],
                    vec![],
                ),
                vec![(route("base"), identity.clone(), None)],
                Some(window),
                cx,
            );
            assert_eq!(
                picker.discovery_retry_routes,
                vec![route("other")],
                "unattempted retry survives another route's successful reopen"
            );
            assert!(
                picker.discovery_error.is_some(),
                "unattempted retry remains visible"
            );
            picker.cancel_reload();
            picker.set_open(false, window, cx);
            picker.discovery_retry_routes.clear();
            picker.discovered_models = vec![
                discovered(route("base"), "old"),
                discovered(route("other"), "keep"),
            ];
            picker
                .discovered_model_identities
                .push((route("base"), identity.clone()));
            picker
                .discovery_denied_routes
                .push((route("base"), identity));
            picker.discovery_error = Some(tokio_util::sync::CancellationToken::new());
            picker.set_open(true, window, cx);
            assert!(
                picker.reload_task.is_none(),
                "unchanged refusal must not dispatch"
            );
            picker.set_open(false, window, cx);
        })
    });
    std::fs::write(
        root.path().join("provider-routes.json"),
        br#"{"default_route":"other","routes":[{"id":"other","provider_id":"other-provider","provider":"openai","endpoint":"https://other.invalid/v1","model":"fixture"}]}"#,
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.set_open(true, window, cx);
            assert!(
                picker.reload_task.is_none(),
                "missing identity must not dispatch"
            );
            picker.set_open(false, window, cx);
        })
    });
    write_route("https://other.invalid/v1");
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.set_open(true, window, cx);
            assert!(
                picker.discovery_error.is_some(),
                "pending failure survives until completion"
            );
            assert_eq!(
                picker.discovered_models,
                vec![(route("other"), "keep".into())],
                "old identity rows disappear before refresh completes"
            );
            assert!(
                picker
                    .discovery_route_cancellations
                    .iter()
                    .any(|(id, _)| *id == route("base"))
            );
            let cancellation = tokio_util::sync::CancellationToken::new();
            let request = super::ReloadRequest {
                data: picker.data.clone(),
                seat: picker.seat.unwrap(),
                discover_models: true,
                discovery_routes: vec![route("base")],
                route_cancellations: vec![(route("base"), cancellation.child_token())],
                request_cancellation: cancellation.child_token(),
                discovery_cancellation: cancellation,
                window: None,
            };
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![],
                    Ok(DiscoveryStatus::Failed),
                    vec![],
                    vec![],
                    vec![route("base")],
                ),
                vec![],
                None,
                cx,
            );
            assert_eq!(
                picker.discovered_models,
                vec![(route("other"), "keep".into())],
                "unrelated cached rows survive failed refresh"
            );
            picker.cancel_reload();
        })
    });
    let previous = runtime
        .catalog_request_identity(&route("base"))
        .unwrap()
        .unwrap();
    picker.update(test_cx, |picker, _| {
        picker
            .discovered_models
            .push(discovered(route("base"), "old during refresh"));
        picker
            .discovered_model_identities
            .push((route("base"), previous.clone()));
    });
    write_route("https://third.invalid/v1");
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    picker.update(test_cx, |picker, cx| {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let request = super::ReloadRequest {
            data: picker.data.clone(),
            seat: picker.seat.unwrap(),
            discover_models: true,
            discovery_routes: vec![route("base")],
            route_cancellations: vec![(route("base"), cancellation.child_token())],
            request_cancellation: cancellation.child_token(),
            discovery_cancellation: cancellation,
            window: None,
        };
        super::update_discovered_models(
            picker,
            &request,
            (
                vec![],
                Ok(DiscoveryStatus::Failed),
                vec![],
                vec![],
                vec![route("base")],
            ),
            vec![(route("base"), previous, None)],
            None,
            cx,
        );
        assert_eq!(
            picker.discovered_models,
            vec![(route("other"), "keep".into())],
            "mid-refresh change removes only stale identity rows"
        );
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn reconnect_discards_only_stale_route_results(test_cx: &mut TestAppContext) {
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let picker = test_cx.update(|cx| {
        let model_data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(model_data))
    });
    let parent = tokio_util::sync::CancellationToken::new();
    let denied = parent.child_token();
    let healthy = parent.child_token();
    picker.update(test_cx, |picker, cx| {
        picker.seat = Some(hull_core::SeatId::new());
        picker
            .discovery_denied_routes
            .push((route("denied"), identity("denied")));
        picker.discovery_route_cancellations = vec![
            (route("denied"), denied.clone()),
            (route("healthy"), healthy.clone()),
        ];
        picker.provider_credentials_changed(&route("denied"), cx);
        assert!(denied.is_cancelled());
        assert!(!healthy.is_cancelled());
        let request = super::ReloadRequest {
            data: picker.data.clone(),
            seat: picker.seat.expect("seat set"),
            discover_models: true,
            discovery_routes: vec![route("denied"), route("healthy")],
            route_cancellations: picker.discovery_route_cancellations.clone(),
            request_cancellation: parent.child_token(),
            discovery_cancellation: parent.clone(),
            window: None,
        };
        super::update_discovered_models(
            picker,
            &request,
            (
                vec![discovered(route("healthy"), "cached")],
                Ok(DiscoveryStatus::Failed),
                vec![],
                vec![route("healthy")],
                vec![route("denied")],
            ),
            vec![(
                route("denied"),
                identity("denied"),
                Some(super::RouteDiscoveryDenial::Provider),
            )],
            None,
            cx,
        );
        assert!(picker.discovery_denied_routes.is_empty());
        assert_eq!(picker.discovery_retry_routes, vec![route("denied")]);
        assert_eq!(
            picker.discovered_models,
            vec![(route("healthy"), "cached".to_owned())]
        );
    });
    drop(picker);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn starting_a_new_reload_cancels_the_previous_reload_task(test_cx: &mut TestAppContext) {
    struct DropSignal(Arc<AtomicBool>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let dropped = Arc::new(AtomicBool::new(false));
    let picker = test_cx.update(|cx| {
        let model_data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(model_data))
    });

    picker.update(test_cx, |picker, cx| {
        let signal = DropSignal(dropped.clone());
        picker.reload_task = Some(cx.spawn(async move |_, _| {
            let _signal = signal;
            futures_util::future::pending::<()>().await;
        }));
    });
    test_cx.run_until_parked();
    picker.update(test_cx, |picker, cx| {
        picker.reload_selection(false, None, None, cx)
    });
    test_cx.run_until_parked();

    assert!(dropped.load(Ordering::SeqCst));
    assert!(test_cx.update(|cx| picker.read(cx).reload_task.is_none()));
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
