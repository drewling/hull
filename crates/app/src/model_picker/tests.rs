use gpui::AppContext;
use tokio_util::sync::CancellationToken;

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

#[gpui::test]
async fn effort_levels_follow_the_selected_models_catalog_entry(
    test_cx: &mut gpui::TestAppContext,
) {
    use hull_runtime::{ConfiguredRouteSummary, ProviderModel, RouteId};
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let model = |id: &str, efforts: &[&str]| ProviderModel {
        id: id.to_owned(),
        display_name: None,
        context_window_tokens: None,
        max_output_tokens: None,
        pricing: None,
        supported_efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
    };
    let route = |id: &str, model: &str| ConfiguredRouteSummary {
        id: RouteId::from(id),
        provider_id: id.to_owned(),
        credential_route: None,
        model: model.to_owned(),
        enabled: true,
        provider_name: "Anthropic",
        oauth_provider: None,
        allows_keyless: false,
        has_credential_metadata: true,
        supports_effort: true,
    };
    let select = |picker: &mut super::ModelPicker, id: &str, model: &str| {
        picker.selection = Some(hull_runtime::SeatModelSelectionView {
            selection: hull_runtime::SeatModelSelection {
                project: None,
                seat: hull_core::SeatId::new(),
                current: None,
            },
            route_settings: None,
            current_route: hull_runtime::SeatModelRouteStatus::Configured {
                route_id: RouteId::from(id),
                provider_id: id.to_owned(),
                provider_name: "Anthropic".to_owned(),
                model: model.to_owned(),
            },
        });
    };
    let (_, window) = test_cx.add_window_view(|_, _| EmptyView);
    window.update(|_, cx| {
        let picker = cx.new(|_| {
            let model_data =
                crate::runtime_data::RuntimeModelData::new(data.host_data(), Some(data.project()));
            let mut picker = super::ModelPicker::new(model_data);
            picker.settings = Some(hull_runtime::HostProviderRouteSettings {
                route_summaries: vec![route("claude", "opus"), route("plain", "unlisted")],
                ..Default::default()
            });
            picker.discovered_models = vec![
                super::DiscoveredModel {
                    route_id: RouteId::from("claude"),
                    model: model("opus", &["low", "high", "xhigh", "max"]),
                },
                super::DiscoveredModel {
                    route_id: RouteId::from("claude"),
                    model: model("haiku", &["low"]),
                },
            ];
            picker
        });
        picker.update(cx, |picker, _| {
            select(picker, "claude", "opus");
            assert_eq!(picker.effort_levels(), ["low", "high", "xhigh", "max"]);
            select(picker, "plain", "unlisted");
            assert!(picker.effort_levels().is_empty());
        });
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

struct EmptyView;
impl gpui::Render for EmptyView {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}
