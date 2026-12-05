use super::*;
use hull_core::{ProjectId, SeatId};
use hull_runtime::RouteId;

fn catalog_models(models: impl IntoIterator<Item = (RouteId, String)>) -> Vec<DiscoveredModel> {
    models
        .into_iter()
        .map(|(route_id, id)| DiscoveredModel {
            route_id,
            model: hull_runtime::ProviderModel {
                supported_efforts: Vec::new(),
                id,
                display_name: None,
                context_window_tokens: None,
                max_output_tokens: None,
                pricing: None,
            },
        })
        .collect()
}

#[test]
fn disabled_models_are_hidden_unless_saved() {
    let base = RouteId::from("base");
    let disabled = RouteId::from("disabled");
    let mut old = configured_summary(
        disabled.clone(),
        "Provider",
        Some(base.clone()),
        "model-old",
    );
    old.enabled = false;
    let settings = HostProviderRouteSettings {
        default_route: Some(base.clone()),
        route_summaries: vec![
            configured_summary(base.clone(), "Provider", None, "model-new"),
            old,
        ],
        ..HostProviderRouteSettings::default()
    };
    let mut selection = selected_catalog_fixture().1;
    selection.selection.current = Some(SeatModelRoute {
        route_id: base.as_str().to_owned(),
    });
    let discovered = catalog_models([
        (base.clone(), "model-old".to_owned()),
        (base, "model-new".to_owned()),
    ]);
    let shown = choices(&settings, Some(&selection), &discovered);
    assert!(!shown.iter().any(|choice| choice.label == "Model Old"));
    selection.selection.current = Some(SeatModelRoute {
        route_id: disabled.as_str().to_owned(),
    });
    let shown = choices(&settings, Some(&selection), &discovered);
    assert!(
        shown
            .iter()
            .any(|choice| choice.label == "Model Old" && choice.selected && choice.disabled)
    );
}

fn configured_summary(
    id: RouteId,
    provider_id: &str,
    credential_route: Option<RouteId>,
    model: &str,
) -> ConfiguredRouteSummary {
    ConfiguredRouteSummary {
        id,
        enabled: true,
        provider_id: provider_id.to_owned(),
        credential_route,
        model: model.to_owned(),
        provider_name: "OpenAI-compatible",
        oauth_provider: None,
        supports_effort: false,
        allows_keyless: false,
        has_credential_metadata: true,
    }
}

#[test]
fn duplicate_models_use_safe_route_labels_without_changing_route_targets() {
    let first = RouteId::from("019a1b2c-0000-7000-8000-000000000001");
    let second = RouteId::from("019a1b2c-0000-7000-8000-000000000002");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![
            configured_summary(first.clone(), "first-provider", None, "shared-model"),
            configured_summary(second.clone(), "second-provider", None, "shared-model"),
        ],
        ..HostProviderRouteSettings::default()
    };

    let shown = choices(&settings, None, &[]);

    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].route_label.as_deref(), Some("OpenAI-compatible 1"));
    assert_eq!(shown[1].route_label.as_deref(), Some("OpenAI-compatible 2"));
    assert!(matches!(
        &shown[0].target,
        Some(ModelChoiceTarget::Configured(route))
            if route.route_id == first.as_str()
    ));
    assert!(matches!(
        &shown[1].target,
        Some(ModelChoiceTarget::Configured(route))
            if route.route_id == second.as_str()
    ));
    assert!(
        shown
            .iter()
            .all(|choice| !choice.label.contains("019a1b2c"))
    );
    assert_eq!(shown[0].heading.as_deref(), Some("OpenAI-compatible"));
    assert_eq!(shown[1].heading, None);

    let discovered = catalog_models([
        (first.clone(), "shared-model".to_owned()),
        (second.clone(), "shared-model".to_owned()),
    ]);
    let shown = choices(&settings, None, &discovered);
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].heading.as_deref(), Some("OpenAI-compatible"));
    assert_eq!(shown[1].heading, None);
    for (choice, route) in shown.iter().zip([first, second]) {
        assert!(matches!(
            &choice.target,
            Some(ModelChoiceTarget::Catalog { source_route, model })
                if source_route == &route && model == "shared-model"
        ));
    }
    assert_ne!(shown[0].route_label, shown[1].route_label);
}

#[test]
fn empty_route_snapshot_offers_generic_connect_action_and_unreadable_stays_empty() {
    let no_routes = choices(&HostProviderRouteSettings::default(), None, &[]);
    assert_eq!(no_routes.len(), 1);
    assert_eq!(no_routes[0].label, "Connect a provider to choose a model");
    let unreadable = HostProviderRouteSettings {
        provider_config_unavailable: true,
        ..HostProviderRouteSettings::default()
    };
    assert!(choices(&unreadable, None, &[]).is_empty());
}

fn selected_catalog_fixture() -> (
    HostProviderRouteSettings,
    SeatModelSelectionView,
    Vec<DiscoveredModel>,
) {
    let primary = RouteId::from("primary");
    let catalog = RouteId::from("catalog-large");
    let custom = RouteId::from("catalog-custom");
    let settings = HostProviderRouteSettings {
        default_route: Some(primary.clone()),
        route_summaries: vec![
            configured_summary(primary.clone(), "qa-local", None, "mock-chat"),
            configured_summary(
                catalog.clone(),
                "catalog-large",
                Some(primary.clone()),
                "mock-chat-large",
            ),
            configured_summary(
                custom,
                "catalog-custom",
                Some(primary.clone()),
                "mock-chat-custom",
            ),
        ],
        ..HostProviderRouteSettings::default()
    };
    let selection = SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: Some(ProjectId::new()),
            seat: SeatId::new(),
            current: Some(SeatModelRoute {
                route_id: catalog.as_str().to_owned(),
            }),
        },
        route_settings: Some(settings.clone()),
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: catalog.clone(),
            provider_id: "catalog-large".to_owned(),
            provider_name: "OpenAI-compatible".to_owned(),
            model: "mock-chat-large".to_owned(),
        },
    };
    let models = catalog_models([
        (primary.clone(), "mock-chat".to_owned()),
        (primary.clone(), "mock-chat-large".to_owned()),
        (primary.clone(), "mock-chat-mini".to_owned()),
        (catalog.clone(), "mock-chat".to_owned()),
        (catalog.clone(), "mock-chat-large".to_owned()),
        (catalog, "mock-chat-mini".to_owned()),
    ]);
    (settings, selection, models)
}
