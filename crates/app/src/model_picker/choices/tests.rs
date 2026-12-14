use super::*;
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

    assert_ne!(shown[0].route_label, shown[1].route_label);
}

#[test]
fn only_models_enabled_in_settings_are_offered() {
    let base = RouteId::from("base");
    let mut unchecked = configured_summary(
        RouteId::from("unchecked"),
        "unchecked",
        Some(base.clone()),
        "unchecked-model",
    );
    unchecked.enabled = false;
    let settings = HostProviderRouteSettings {
        route_summaries: vec![
            configured_summary(base.clone(), "base", None, "checked-model"),
            unchecked,
        ],
        ..HostProviderRouteSettings::default()
    };
    let mut discovered = catalog_models([
        (base.clone(), "checked-model".to_owned()),
        (base.clone(), "unchecked-model".to_owned()),
        (base, "never-checked-model".to_owned()),
    ]);
    discovered[0].model.display_name = Some("Checked Model".to_owned());

    let shown = choices(&settings, None, &discovered);

    let labels: Vec<_> = shown.iter().map(|choice| choice.label.as_str()).collect();
    assert_eq!(labels, ["Checked Model"]);
    assert!(matches!(
        &shown[0].target,
        Some(ModelChoiceTarget::Configured(route)) if route.route_id == "base"
    ));
}

#[test]
fn fresh_openai_models_open_their_exact_settings_checkbox() {
    let base = RouteId::from("openai_siwc");
    let mut openai = configured_summary(base.clone(), "openai-siwc", None, "gpt-6.2-astra");
    openai.provider_name = "OpenAI";
    openai.oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
    let settings = HostProviderRouteSettings {
        route_summaries: vec![openai],
        ..HostProviderRouteSettings::default()
    };
    let mut discovered = catalog_models([
        (base.clone(), "gpt-6.2-astra".to_owned()),
        (base, "gpt-6.3-astra".to_owned()),
    ]);
    discovered[1].model.display_name = Some("GPT-6.3 Astra".to_owned());

    let shown = choices(&settings, None, &discovered);

    assert_eq!(shown.len(), 2);
    assert_eq!(shown[1].heading.as_deref(), Some("More models"));
    assert_eq!(shown[1].label, "GPT-6.3 Astra");
    assert_eq!(
        shown[1].route_label.as_deref(),
        Some("Availability not checked")
    );
    assert!(matches!(
        &shown[1].target,
        Some(ModelChoiceTarget::ManageDiscovered { route, model })
            if route == "openai_siwc" && model == "gpt-6.3-astra"
    ));
}

#[test]
fn disabled_openai_models_stay_out_of_more_models() {
    let base = RouteId::from("openai_siwc");
    let mut openai = configured_summary(base.clone(), "openai-siwc", None, "gpt-6.2-astra");
    openai.provider_name = "OpenAI";
    openai.oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
    let mut disabled = configured_summary(
        RouteId::from("gpt-6.3-astra"),
        "openai-siwc-gpt-6.3-astra",
        Some(base.clone()),
        "gpt-6.3-astra",
    );
    disabled.enabled = false;
    disabled.provider_name = "OpenAI";
    disabled.oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
    let settings = HostProviderRouteSettings {
        route_summaries: vec![openai, disabled],
        ..HostProviderRouteSettings::default()
    };

    let shown = choices(
        &settings,
        None,
        &catalog_models([(base, "gpt-6.3-astra".to_owned())]),
    );

    assert!(
        shown
            .iter()
            .all(|choice| choice.heading.as_deref() != Some("More models"))
    );
}
