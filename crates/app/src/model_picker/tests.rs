use super::has_no_configured_model;
use super::menu::selection_notice;
use gpui::AppContext;
use hull_core::SeatModelRoute;
use hull_runtime::{HostProviderRouteSettings, RouteId};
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

#[gpui::test]
async fn dismissing_picker_cancels_provider_model_discovery(test_cx: &mut gpui::TestAppContext) {
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let cancellation = CancellationToken::new();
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
    window.update(|_, cx| {
        let picker = cx.new(|_| {
            let model_data =
                crate::runtime_data::RuntimeModelData::new(data.host_data(), Some(data.project()));
            let mut picker = super::ModelPicker::new(model_data);
            picker.open = true;
            picker.discovery_cancellation = Some(cancellation.clone());
            picker
        });
        picker.update(cx, |picker, cx| picker.set_open(false, cx));
    });
    assert!(cancellation.is_cancelled());
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
