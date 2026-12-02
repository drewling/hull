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

use super::super::ModelPicker;
use super::{DiscoveryStatus, discovery_status, list_routes_until};
use crate::runtime_data::RuntimeModelData;

type Listing = Pin<Box<dyn Future<Output = Result<RouteModelDiscovery, String>>>>;
type Budget = Pin<Box<dyn Future<Output = ()>>>;

fn route(id: &str) -> RouteId {
    RouteId::from(id)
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
    let model_ids: Vec<String> = list.iter().map(|model| (*model).to_owned()).collect();
    Box::pin(async move { Ok(RouteModelDiscovery::Complete { model_ids }) })
}

fn incomplete_models(list: &[&str]) -> Listing {
    let model_ids: Vec<String> = list.iter().map(|model| (*model).to_owned()).collect();
    Box::pin(async move { Ok(RouteModelDiscovery::Incomplete { model_ids }) })
}

fn failed_models() -> Listing {
    Box::pin(async {
        Ok(RouteModelDiscovery::Failed {
            reason: "provider details must not reach the UI".to_owned(),
            retryable: true,
        })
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
    (models, status)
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
                Ok(RouteModelDiscovery::Failed {
                    reason: "refused".to_owned(),
                    retryable: false,
                })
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
                Ok(RouteModelDiscovery::Failed {
                    reason: "refused".to_owned(),
                    retryable: false,
                })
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
fn unsupported_sign_in_reports_capability_without_losing_other_models() {
    let routes = [route("a"), route("b")];
    let (found, status) = run(
        &routes,
        |id| {
            if id.as_str() == "a" {
                models(&["m1"])
            } else {
                Box::pin(async { Ok(RouteModelDiscovery::Unsupported) })
            }
        },
        budget_never,
        false,
    );
    assert_eq!(found, vec![(route("a"), "m1".to_owned())]);
    assert_eq!(status, Ok(DiscoveryStatus::Unsupported));
    assert_eq!(
        discovery_status(status),
        Some(hull_runtime::MODEL_DISCOVERY_UNSUPPORTED)
    );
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
}

#[test]
fn a_cancelled_listing_starts_no_route() {
    let routes = [route("a")];
    let (found, status) = run(&routes, |_| models(&["m1"]), budget_never, true);
    assert!(found.is_empty());
    assert_eq!(status, Ok(DiscoveryStatus::Complete));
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
        picker.discovered_models = vec![(route.clone(), "gpt-6".to_owned())];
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
    use crate::toast_stack::ToastWindowExt as _;
    use gpui::{InteractiveElement as _, ParentElement as _};

    struct Harness(gpui::FocusHandle);
    impl gpui::Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
                .id("composer-focus")
                .track_focus(&self.0)
                .child("Composer")
        }
    }
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let picker = test_cx.update(|cx| {
        let model_data = RuntimeModelData::new(data.host_data(), Some(data.project()));
        cx.new(|_| ModelPicker::new(model_data))
    });
    let focus = test_cx.update(|cx| cx.focus_handle());
    let target = focus.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|_| Harness(target));
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let cancellation = tokio_util::sync::CancellationToken::new();
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.set_discovery_focus(focus.clone());
            picker.open = true;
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
                    vec![(route("a"), "partial".to_owned())],
                    Ok(DiscoveryStatus::Unsupported),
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
                    hull_runtime::MODEL_DISCOVERY_UNSUPPORTED.to_owned()
                ))
            );
            assert!(picker.discovery_error.is_none());
            assert!(!picker.choices().iter().any(|choice| {
                matches!(
                    choice.target,
                    Some(crate::composer_pill::ModelChoiceTarget::RetryDiscovery(_))
                )
            }));
            assert!(
                !window.has_toast1::<super::DiscoveryToast>(("discovery", cx.entity_id()), cx,)
            );
            assert_eq!(
                picker.discovered_models,
                vec![(route("a"), "partial".to_owned())]
            );
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![(route("a"), "partial".to_owned())],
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
                    vec![(route("a"), "partial".to_owned())],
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
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![(route("a"), "partial".to_owned())],
                    Ok(DiscoveryStatus::Failed),
                    vec![route("a")],
                    vec![],
                    vec![],
                ),
                vec![],
                Some(window),
                cx,
            );
            assert_eq!(
                picker.discovered_models,
                vec![(route("a"), "partial".to_owned())]
            );
        });
    });
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some(super::super::MODEL_DISCOVERY_FAILED))
                && snapshots.iter().any(|snapshot| {
                    snapshot.label() == Some("Retry") && snapshot.bounds().origin.y >= gpui::px(24.)
                })
        },
    )
    .await;
    assert!(
        snapshots
            .iter()
            .any(|snapshot| snapshot.label() == Some("Retry"))
    );
    window.update(|window, cx| {
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true))
        })
    }));
    let keystroke = gpui::Keystroke::parse("space").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    window.update(|window, cx| {
        assert!(focus.is_focused(window));
        picker.update(cx, |picker, cx| picker.set_open(false, window, cx));
        let picker = picker.read(cx);
        assert!(
            picker.discovery_error.is_none(),
            "Retry clears the discovery error"
        );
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
            picker.discovered_models = vec![(route("healthy"), "cached".to_owned())];
            super::update_discovered_models(
                picker,
                &request,
                (
                    vec![(route("temporary"), "new".to_owned())],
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
        picker.discovered_models = vec![(route("healthy"), "cached".into())];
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
                vec![(route("stale"), "obsolete".into())],
                Ok(DiscoveryStatus::Complete),
                vec![],
                vec![route("stale")],
                vec![],
            ),
            vec![(route("stale"), old_identity, false)],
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
                vec![(route("base"), identity.clone(), false)],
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
                    vec![(route("base"), "new".into())],
                    Ok(DiscoveryStatus::Complete),
                    vec![],
                    vec![route("base")],
                    vec![],
                ),
                vec![(route("base"), identity.clone(), false)],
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
                (route("base"), "old".into()),
                (route("other"), "keep".into()),
            ];
            picker
                .discovered_model_identities
                .push((route("base"), identity.clone()));
            picker
                .discovery_denied_routes
                .push((route("base"), identity));
            picker.discovery_error = Some((
                super::super::MODEL_DISCOVERY_FAILED,
                tokio_util::sync::CancellationToken::new(),
            ));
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
            .push((route("base"), "old during refresh".into()));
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
            vec![(route("base"), previous, false)],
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
                vec![(route("healthy"), "cached".to_owned())],
                Ok(DiscoveryStatus::Failed),
                vec![],
                vec![route("healthy")],
                vec![route("denied")],
            ),
            vec![(route("denied"), identity("denied"), true)],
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
