use super::*;
use hull_runtime::RouteId;

fn listed(account: &RouteId, id: &str) -> DiscoveredModel {
    DiscoveredModel {
        route_id: account.clone(),
        model: hull_runtime::ProviderModel {
            speeds: Vec::new(),
            accepts_images: None,
            supported_efforts: Vec::new(),
            id: id.to_owned(),
            display_name: None,
            context_window_tokens: None,
            max_output_tokens: None,
        },
    }
}

fn account(id: &RouteId, model: &str) -> ConfiguredRouteSummary {
    ConfiguredRouteSummary {
        id: id.clone(),
        provider_id: id.as_str().to_owned(),
        model: model.to_owned(),
        hidden_models: Vec::new(),
        provider_name: "OpenAI-compatible",
        oauth_provider: None,
        supports_effort: false,
        allows_keyless: false,
        has_credential_metadata: true,
    }
}

fn rows(shown: &[ModelPickerChoice]) -> Vec<(&str, &str, &str, bool, bool)> {
    shown
        .iter()
        .map(|choice| {
            let Some(ModelChoiceTarget::Configured(route)) = &choice.target else {
                panic!("every row picks a model");
            };
            (
                route.account.as_str(),
                route.model.as_str(),
                choice.route_label.as_deref().expect("account"),
                choice.selected,
                choice.disabled,
            )
        })
        .collect()
}

#[test]
fn every_account_offers_each_model_it_lists_once() {
    let first = RouteId::from("019a1b2c-0000-7000-8000-000000000001");
    let second = RouteId::from("019a1b2c-0000-7000-8000-000000000002");
    let mut out = account(&RouteId::from("out"), "signed-out-model");
    out.oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
    out.has_credential_metadata = false;
    let settings = HostProviderRouteSettings {
        route_summaries: vec![account(&first, "astra"), account(&second, "astra"), out],
        ..HostProviderRouteSettings::default()
    };
    let lists = [listed(&first, "astra"), listed(&first, "luna")];
    let lists: Vec<_> = lists.iter().collect();

    // The second account has no list yet, so it offers its starting model. The seat's model is
    // listed even though its account's list no longer has it.
    let shown = choices(&settings, Some((first.as_str(), "retired")), &lists);

    let (a, b) = ("OpenAI-compatible 1", "OpenAI-compatible 2");
    assert_eq!(
        rows(&shown),
        [
            (first.as_str(), "retired", a, true, false),
            (first.as_str(), "astra", a, false, false),
            (first.as_str(), "luna", a, false, false),
            (second.as_str(), "astra", b, false, false),
        ]
    );
    assert_eq!(shown[0].heading.as_deref(), Some("OpenAI-compatible"));
    assert!(
        shown
            .iter()
            .all(|choice| !choice.label.contains("019a1b2c"))
    );

    // A model turned off for an account leaves the menu, unless the seat is on it.
    let mut settings = settings;
    settings.route_summaries[0].hidden_models = vec!["astra".into(), "retired".into()];
    let shown = choices(&settings, Some((first.as_str(), "retired")), &lists);
    let models: Vec<_> = rows(&shown).iter().map(|row| (row.0, row.1)).collect();
    assert_eq!(
        models,
        [
            (first.as_str(), "retired"),
            (first.as_str(), "luna"),
            (second.as_str(), "astra"),
        ]
    );

    // A signed-out account shows only the seat's model, which cannot be chosen.
    let shown = choices(&settings, Some(("out", "signed-out-model")), &[]);
    assert_eq!(
        rows(&shown).last(),
        Some(&("out", "signed-out-model", "OpenAI-compatible 3", true, true))
    );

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
}
