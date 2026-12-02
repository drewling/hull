use super::menu::{selection_notice, unavailable_saved_model_label};
use super::{MODEL_DISCOVERY_FAILED, discovery, has_no_configured_model};
use crate::model_picker::pending_failure_message;
use gpui::AppContext;
use hull_core::SeatModelRoute;
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, RouteId};
use tokio_util::sync::CancellationToken;

#[test]
fn empty_route_snapshot_identifies_no_model_before_selection_loads() {
    assert!(has_no_configured_model(Some(
        &HostProviderRouteSettings::default()
    )));
    assert!(!has_no_configured_model(Some(&HostProviderRouteSettings {
        provider_config_unavailable: true,
        ..HostProviderRouteSettings::default()
    })));

    let route_id = RouteId::from("openai:standard");
    let configured = HostProviderRouteSettings {
        configured_routes: vec![route_id],
        ..HostProviderRouteSettings::default()
    };
    assert!(!has_no_configured_model(Some(&configured)));
    assert!(!has_no_configured_model(None));
}

#[test]
fn unavailable_selection_keeps_only_a_still_configured_saved_model_label() {
    let route_id = RouteId::from("openai:standard");
    let settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_summaries: vec![ConfiguredRouteSummary {
            enabled: true,
            id: route_id.clone(),
            provider_id: "openai".to_owned(),
            credential_route: None,
            model: "gpt-test".to_owned(),
            provider_name: "OpenAI",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: false,
            has_credential_metadata: false,
        }],
        ..HostProviderRouteSettings::default()
    };
    let explicit = SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
    };

    assert_eq!(
        unavailable_saved_model_label(&explicit, Some(&settings)).as_deref(),
        Some("GPT-Test")
    );
}

#[test]
fn pending_subscription_model_uses_the_model_name_not_the_route_id() {
    let route = SeatModelRoute {
        route_id: "anthropic-subscription".to_owned(),
    };
    let selection = hull_runtime::SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: None,
            seat: hull_core::SeatId::new(),
            revision: 1,
            current: Some(route.clone()),
            pending: Some(route),
            pending_failed: false,
        },
        route_settings: None,
        current_route: hull_runtime::SeatModelRouteStatus::Unavailable {
            reason: hull_runtime::SeatModelUnavailableReason::RouteRemoved,
        },
        pending_route: Some(hull_runtime::SeatModelRouteStatus::Configured {
            route_id: RouteId::from("anthropic-subscription"),
            provider_id: "anthropic-subscription".to_owned(),
            provider_name: "anthropic-subscription".to_owned(),
            model: "claude-haiku-5-5".to_owned(),
        }),
    };
    assert_eq!(
        selection_notice(&selection).as_deref(),
        Some("Next: Claude Haiku 5.5")
    );
}

#[test]
fn failed_pending_model_change_is_not_presented_as_next_turn() {
    let pending = SeatModelRoute {
        route_id: "openai:removed".to_owned(),
    };
    let selection = hull_runtime::SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: Some(hull_core::ProjectId::new()),
            seat: hull_core::SeatId::new(),
            revision: 2,
            current: Some(SeatModelRoute {
                route_id: "openai:current".to_owned(),
            }),
            pending: Some(pending),
            pending_failed: true,
        },
        route_settings: None,
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: RouteId::from("openai:current"),
            provider_id: "openai".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "gpt-test".to_owned(),
        },
        pending_route: Some(hull_runtime::SeatModelRouteStatus::Unavailable {
            reason: hull_runtime::SeatModelUnavailableReason::RouteRemoved,
        }),
    };

    assert_eq!(
        selection_notice(&selection).as_deref(),
        Some("Couldn’t apply the pending model. Current selection shown.")
    );
}

fn pending_failed_view(
    pending: SeatModelRoute,
    route_settings: Option<HostProviderRouteSettings>,
    pending_route: Option<hull_runtime::SeatModelRouteStatus>,
) -> hull_runtime::SeatModelSelectionView {
    hull_runtime::SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: Some(hull_core::ProjectId::new()),
            seat: hull_core::SeatId::new(),
            revision: 2,
            current: Some(SeatModelRoute {
                route_id: "openai:current".to_owned(),
            }),
            pending: Some(pending),
            pending_failed: true,
        },
        route_settings,
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: RouteId::from("openai:current"),
            provider_id: "openai".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "gpt-current".to_owned(),
        },
        pending_route,
    }
}

#[test]
fn failed_pending_notice_names_a_resolved_target() {
    let route_id = RouteId::from("anthropic:sonnet");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![ConfiguredRouteSummary {
            enabled: true,
            id: route_id.clone(),
            provider_id: "anthropic".to_owned(),
            credential_route: None,
            model: "Claude Sonnet 5.5".to_owned(),
            provider_name: "Anthropic",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: true,
            has_credential_metadata: true,
        }],
        ..HostProviderRouteSettings::default()
    };
    let pending = SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
    };
    let view = pending_failed_view(
        pending,
        Some(settings),
        Some(hull_runtime::SeatModelRouteStatus::Configured {
            route_id,
            provider_id: "anthropic".to_owned(),
            provider_name: "Anthropic".to_owned(),
            model: "Claude Sonnet 5.5".to_owned(),
        }),
    );

    assert_eq!(
        pending_failure_message(&view),
        "Couldn’t apply Claude Sonnet 5.5. Current selection shown."
    );
}

#[test]
fn failed_pending_notice_disambiguates_duplicate_routes() {
    let first = RouteId::from("openai:first");
    let second = RouteId::from("openai:second");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![
            ConfiguredRouteSummary {
                enabled: true,
                id: first,
                provider_id: "openai".to_owned(),
                credential_route: None,
                model: "gpt-4.1".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: true,
                has_credential_metadata: true,
            },
            ConfiguredRouteSummary {
                enabled: true,
                id: second.clone(),
                provider_id: "openai".to_owned(),
                credential_route: None,
                model: "gpt-4.1".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: true,
                has_credential_metadata: true,
            },
        ],
        ..HostProviderRouteSettings::default()
    };
    let pending = SeatModelRoute {
        route_id: second.as_str().to_owned(),
    };
    let view = pending_failed_view(
        pending,
        Some(settings),
        Some(hull_runtime::SeatModelRouteStatus::Configured {
            route_id: second,
            provider_id: "openai".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "gpt-4.1".to_owned(),
        }),
    );

    assert_eq!(
        pending_failure_message(&view),
        "Couldn’t apply GPT-4.1 · OpenAI 2. Current selection shown."
    );
}

#[test]
fn failed_pending_notice_uses_target_summary_when_resolved_route_is_stale() {
    let stale_route = RouteId::from("openai:first");
    let pending_route = RouteId::from("openai:second");
    let duplicate_route = RouteId::from("openai:third");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![
            ConfiguredRouteSummary {
                enabled: true,
                id: stale_route.clone(),
                provider_id: "first".to_owned(),
                credential_route: None,
                model: "stale-model".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: true,
                has_credential_metadata: true,
            },
            ConfiguredRouteSummary {
                enabled: true,
                id: pending_route.clone(),
                provider_id: "second".to_owned(),
                credential_route: None,
                model: "gpt-4.1".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: true,
                has_credential_metadata: true,
            },
            ConfiguredRouteSummary {
                enabled: true,
                id: duplicate_route,
                provider_id: "third".to_owned(),
                credential_route: None,
                model: "gpt-4.1".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: true,
                has_credential_metadata: true,
            },
        ],
        ..HostProviderRouteSettings::default()
    };
    let pending = SeatModelRoute {
        route_id: pending_route.as_str().to_owned(),
    };
    let view = pending_failed_view(
        pending,
        Some(settings),
        Some(hull_runtime::SeatModelRouteStatus::Configured {
            route_id: stale_route,
            provider_id: "first".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "stale-model".to_owned(),
        }),
    );

    assert_eq!(
        pending_failure_message(&view),
        "Couldn’t apply GPT-4.1 · OpenAI 2. Current selection shown."
    );
}

#[test]
fn failed_pending_notice_uses_generic_copy_for_long_model_names() {
    let long_model = "a-model-name-that-would-overflow-the-status-row";
    let route_id = RouteId::from("anthropic:long");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![ConfiguredRouteSummary {
            enabled: true,
            id: route_id.clone(),
            provider_id: "anthropic".to_owned(),
            credential_route: None,
            model: long_model.to_owned(),
            provider_name: "Anthropic",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: true,
            has_credential_metadata: true,
        }],
        ..HostProviderRouteSettings::default()
    };
    let pending = SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
    };
    let view = pending_failed_view(
        pending,
        Some(settings),
        Some(hull_runtime::SeatModelRouteStatus::Configured {
            route_id,
            provider_id: "anthropic".to_owned(),
            provider_name: "Anthropic".to_owned(),
            model: long_model.to_owned(),
        }),
    );

    assert_eq!(
        pending_failure_message(&view),
        "Couldn’t apply the pending model. Current selection shown."
    );
}

#[gpui::test]
async fn stalled_provider_discovery_surfaces_a_timeout_error() {
    let result = discovery::complete_before_timeout(
        futures_util::future::pending::<discovery::DiscoveryStatus>(),
        futures_util::future::ready(()),
    )
    .await;

    assert_eq!(
        discovery::discovery_status(result),
        Some(MODEL_DISCOVERY_FAILED)
    );
}

#[gpui::test]
async fn dismissing_picker_cancels_provider_model_discovery(test_cx: &mut gpui::TestAppContext) {
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let cancellation = CancellationToken::new();
    let request_cancellation = cancellation.child_token();
    struct Harness;
    impl gpui::Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }
    let (_, window) = test_cx.add_window_view(|_, _| Harness);
    window.update(|window, cx| {
        let picker = cx.new(|_| {
            let model_data =
                crate::runtime_data::RuntimeModelData::new(data.host_data(), Some(data.project()));
            let mut picker = super::ModelPicker::new(model_data);
            picker.open = true;
            picker.discovery_cancellation = Some(cancellation.clone());
            picker
        });
        picker.update(cx, |picker, cx| picker.set_open(false, window, cx));
    });
    assert!(cancellation.is_cancelled());
    assert!(request_cancellation.is_cancelled());
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn stalled_model_selection_can_become_a_retryable_error() {
    let result = discovery::complete_before_timeout(
        futures_util::future::pending::<()>(),
        futures_util::future::ready(()),
    )
    .await;

    assert_eq!(result, Err(()));
}
