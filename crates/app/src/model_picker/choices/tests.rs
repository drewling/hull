use super::*;
use hull_runtime::RouteId;

fn catalog_models(models: impl IntoIterator<Item = (RouteId, String)>) -> Vec<DiscoveredModel> {
    models
        .into_iter()
        .map(|(route_id, id)| DiscoveredModel {
            route_id,
            model: hull_runtime::ProviderModel {
                speeds: Vec::new(),
                accepts_images: None,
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
    assert_eq!(shown[0].model_id.as_deref(), Some("shared-model"));
    assert_eq!(shown[1].model_id.as_deref(), Some("shared-model"));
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
    // The composer has no model list, so a provider's own spelling must not rename the model here.
    discovered[0].model.display_name = Some("Checked-Model".to_owned());

    let shown = choices(&settings, None, &discovered);

    let labels: Vec<_> = shown.iter().map(|choice| choice.label.as_str()).collect();
    assert_eq!(labels, ["Checked Model"]);
    for (id, name) in [
        ("claude-haiku-4-5-20251001", "Claude Haiku 4.5"),
        ("claude-sonnet-4-5", "Claude Sonnet 4.5"),
        ("claude-sonnet-4-5-20250929", "Claude Sonnet 4.5"),
        ("openai/gpt-5", "GPT-5"),
        ("x-ai/grok-4", "Grok 4"),
        ("/Users/me/models/llama-3_8b", "Llama 3 8b"),
    ] {
        assert_eq!(crate::model_display::name(id), name, "{id}");
    }
    assert!(matches!(
        &shown[0].target,
        Some(ModelChoiceTarget::Configured(route)) if route.route_id == "base"
    ));
}

#[test]
fn a_model_saved_at_several_efforts_is_listed_once_for_each_account() {
    let route = |id: &str, account: Option<&str>, model: &str| {
        configured_summary(RouteId::from(id), id, account.map(RouteId::from), model)
    };
    let effort = |id: &str, effort: &str| {
        let defaults = hull_runtime::ProviderRequestDefaults {
            effort: Some(effort.to_owned()),
            ..Default::default()
        };
        (RouteId::from(id), defaults)
    };
    let settings = HostProviderRouteSettings {
        route_summaries: vec![
            route("first", None, "astra"),
            route("astra-high", Some("first"), "astra"),
            route("luna-low", Some("first"), "luna"),
            route("luna-high", Some("first"), "luna"),
            route("terra-medium", Some("first"), "terra"),
            route("terra-low", Some("first"), "terra"),
            route("second", None, "astra"),
        ],
        request_defaults: vec![
            effort("first", "low"),
            effort("astra-high", "high"),
            effort("luna-low", "low"),
            effort("luna-high", "high"),
            effort("terra-medium", "medium"),
            effort("terra-low", "low"),
        ],
        ..HostProviderRouteSettings::default()
    };

    // The default is the second saved copy of its model: that copy is the ticked row, so picking
    // it again changes nothing.
    let shown = choices(&settings, Some("astra-high"), &[]);

    let rows: Vec<_> = shown
        .iter()
        .map(|choice| {
            let Some(ModelChoiceTarget::Configured(route)) = &choice.target else {
                panic!("every row picks a saved route");
            };
            (
                route.route_id.as_str(),
                choice.route_label.as_deref().expect("account"),
                choice.selected,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("astra-high", "OpenAI-compatible 1", true),
            // Another model keeps the current effort when it is saved at it.
            ("luna-high", "OpenAI-compatible 1", false),
            // Otherwise its first saved copy applies.
            ("terra-medium", "OpenAI-compatible 1", false),
            ("second", "OpenAI-compatible 2", false),
        ]
    );
}
