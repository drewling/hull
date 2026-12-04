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
            source: ModelCatalogSource::Live,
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
    selection.selection.pending = None;
    let discovered = catalog_models([
        (base.clone(), "model-old".to_owned()),
        (base, "model-new".to_owned()),
    ]);
    let shown = choices(&settings, Some(&selection), true, &discovered);
    assert!(!shown.iter().any(|choice| choice.label == "Model Old"));
    selection.selection.current = Some(SeatModelRoute {
        route_id: disabled.as_str().to_owned(),
    });
    let shown = choices(&settings, Some(&selection), true, &discovered);
    assert!(
        shown
            .iter()
            .any(|choice| choice.label == "Model Old" && choice.selected && choice.disabled)
    );
}

#[test]
fn live_menu_keeps_older_models_and_saved_selection() {
    let route_id = RouteId::from("primary");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![configured_summary(
            route_id.clone(),
            "provider",
            None,
            "model-haiku-4-5",
        )],
        ..HostProviderRouteSettings::default()
    };
    let mut selection = selected_catalog_fixture().1;
    selection.selection.current = Some(SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
    });
    selection.route_settings = Some(settings.clone());
    let models = catalog_models([
        (route_id.clone(), "model-haiku-4-5".to_owned()),
        (route_id.clone(), "model-haiku-5-5".to_owned()),
        (route_id.clone(), "model-sonnet-5-5".to_owned()),
    ]);
    let shown = choices(&settings, Some(&selection), true, &models);
    assert!(
        shown
            .iter()
            .any(|choice| choice.selected && choice.label == "Model Haiku 4.5")
    );
    assert!(shown.iter().any(|choice| matches!(&choice.target, Some(ModelChoiceTarget::Catalog { model, .. }) if model == "model-haiku-5-5")));
    assert!(
        shown
            .iter()
            .any(|choice| choice.label == "Model Sonnet 5.5")
    );
    let without_selection = choices(&settings, None, true, &models);
    assert!(
        without_selection
            .iter()
            .any(|choice| choice.label == "Model Haiku 4.5")
    );
}

#[test]
fn picker_shows_every_model_discovered_from_connected_routes() {
    let route_id = RouteId::from("openai-primary");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id.clone(),
            enabled: true,
            provider_id: "openai-primary".into(),
            credential_route: None,
            model: "gpt-existing".into(),
            provider_name: "OpenAI",
            oauth_provider: Some(hull_runtime::auth::AuthProvider::OpenAi),
            supports_effort: true,
            allows_keyless: false,
            has_credential_metadata: true,
        }],
        ..HostProviderRouteSettings::default()
    };
    let offered = choices(
        &settings,
        None,
        true,
        &catalog_models([
            (route_id.clone(), "gpt-offered".to_owned()),
            (route_id.clone(), "gpt-existing".to_owned()),
        ]),
    );
    assert_eq!(offered.len(), 2);
    assert_eq!(offered[0].label, "GPT-Offered");
    assert_eq!(offered[1].label, "GPT-Existing");
    assert_eq!(offered[0].heading.as_deref(), Some("OpenAI"));
    assert!(offered.iter().all(|choice| {
        matches!(
            &choice.target,
            Some(ModelChoiceTarget::Catalog { source_route, model })
                if source_route == &route_id && crate::model_display::name(model) == choice.label
        )
    }));

    let signed_out = HostProviderRouteSettings {
        route_summaries: vec![ConfiguredRouteSummary {
            has_credential_metadata: false,
            ..settings.route_summaries[0].clone()
        }],
        ..settings
    };
    let offered = choices(
        &signed_out,
        None,
        true,
        &catalog_models([(route_id, "not-connected".to_owned())]),
    );
    assert!(matches!(
        offered.as_slice(),
        [ModelPickerChoice {
            target: Some(ModelChoiceTarget::OpenSettings),
            ..
        }]
    ));
}

#[test]
fn an_unselected_seat_does_not_mark_the_host_default_as_selected() {
    let (settings, mut selection, _) = selected_catalog_fixture();
    selection.selection.current = None;
    let shown = choices(&settings, Some(&selection), false, &[]);
    assert!(!shown.iter().any(|choice| choice.selected));
}

#[test]
fn a_removed_saved_model_row_does_not_repeat_itself() {
    let (settings, mut selection, _) = selected_catalog_fixture();
    selection.selection.current = Some(SeatModelRoute {
        route_id: "deleted-route".to_owned(),
    });
    let shown = choices(&settings, Some(&selection), false, &[]);
    let removed = &shown[0];
    assert!(removed.selected && removed.target.is_none());
    assert_eq!(removed.label, REMOVED_MODEL_LABEL);
    assert_eq!(
        removed.disabled_reason.as_deref(),
        Some("Choose another configured model")
    );
    // The two framed lines are distinct: saved state and recovery action.
    let lines = [&removed.label, removed.disabled_reason.as_ref().unwrap()];
    assert!(
        lines
            .iter()
            .enumerate()
            .all(|(index, line)| { lines.iter().skip(index + 1).all(|other| other != line) })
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

    let shown = choices(&settings, None, false, &[]);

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
    assert_eq!(shown[0].heading, None);
    assert_eq!(shown[1].heading, None);

    let discovered = catalog_models([
        (first.clone(), "shared-model".to_owned()),
        (second.clone(), "shared-model".to_owned()),
    ]);
    let shown = choices(&settings, None, true, &discovered);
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

fn oauth_route_summary(
    id: &str,
    provider_name: &'static str,
    auth: hull_runtime::auth::AuthProvider,
) -> ConfiguredRouteSummary {
    ConfiguredRouteSummary {
        id: RouteId::from(id),
        enabled: true,
        provider_id: id.to_owned(),
        credential_route: None,
        model: "saved-model".to_owned(),
        provider_name,
        oauth_provider: Some(auth),
        supports_effort: true,
        allows_keyless: false,
        has_credential_metadata: false,
    }
}

#[test]
fn empty_route_snapshot_offers_generic_connect_action_and_unreadable_stays_empty() {
    let no_routes = choices(&HostProviderRouteSettings::default(), None, true, &[]);
    assert_eq!(no_routes.len(), 1);
    assert_eq!(no_routes[0].label, "Connect a provider to choose a model");
    let unreadable = HostProviderRouteSettings {
        provider_config_unavailable: true,
        ..HostProviderRouteSettings::default()
    };
    assert!(choices(&unreadable, None, true, &[]).is_empty());
}

#[test]
fn disconnected_oauth_route_offers_generic_connect_action() {
    let anthropic = HostProviderRouteSettings {
        route_summaries: vec![oauth_route_summary(
            "anthropic-route",
            "Anthropic",
            hull_runtime::auth::AuthProvider::Anthropic,
        )],
        ..HostProviderRouteSettings::default()
    };
    let choice = choices(&anthropic, None, true, &[]);
    assert_eq!(choice.len(), 1);
    assert_eq!(choice[0].label, "Connect a provider to choose a model");
    assert_eq!(choice[0].target, Some(ModelChoiceTarget::OpenSettings));
}

#[test]
fn connected_oauth_route_keeps_its_saved_model_without_connect_action() {
    let mut route = oauth_route_summary(
        "anthropic-route",
        "Anthropic",
        hull_runtime::auth::AuthProvider::Anthropic,
    );
    route.has_credential_metadata = true;
    let settings = HostProviderRouteSettings {
        route_summaries: vec![route],
        ..HostProviderRouteSettings::default()
    };
    let choices = choices(&settings, None, true, &[]);

    assert_eq!(choices[0].label, "Saved Model");
    assert!(choices.iter().all(|choice| {
        !matches!(
            choice.target.as_ref(),
            Some(ModelChoiceTarget::OpenSettings)
        )
    }));
}

#[test]
fn configured_oauth_selection_survives_duplicate_metadata_refresh() {
    let (mut settings, mut selection, _) = selected_catalog_fixture();
    let mut first = oauth_route_summary(
        "first",
        "Anthropic",
        hull_runtime::auth::AuthProvider::Anthropic,
    );
    first.has_credential_metadata = true;
    first.credential_route = Some(RouteId::from("account"));
    first.model = "claude-sonnet-4-5".into();
    let mut saved = first.clone();
    saved.id = RouteId::from("saved");
    settings.route_summaries = vec![saved.clone()];
    selection.selection.current = Some(SeatModelRoute {
        route_id: "saved".into(),
    });
    selection.route_settings = Some(settings.clone());
    selection.current_route = hull_runtime::SeatModelRouteStatus::Configured {
        route_id: saved.id.clone(),
        provider_id: saved.provider_id.clone(),
        provider_name: saved.provider_name.to_owned(),
        model: saved.model.clone(),
    };
    let before = choices(&settings, Some(&selection), true, &[]);
    assert!(before.iter().any(|choice| choice.selected
        && choice.target
            == Some(ModelChoiceTarget::Configured(SeatModelRoute {
                route_id: "saved".into()
            }))));
    settings.route_summaries.insert(0, first);
    selection.route_settings = Some(settings.clone());
    let after = choices(&settings, Some(&selection), true, &[]);
    assert!(
        after.iter().any(|choice| choice.selected
            && choice.target
                == Some(ModelChoiceTarget::Configured(SeatModelRoute {
                    route_id: "saved".into()
                }))),
        "refresh must retain the explicitly selected route"
    );
    assert_eq!(
        after.len(),
        1,
        "duplicate model metadata stays deduplicated"
    );
    selection.selection.pending = Some(SeatModelRoute {
        route_id: "first".into(),
    });
    let pending = choices(&settings, Some(&selection), true, &[]);
    assert!(
        pending
            .iter()
            .any(|choice| choice.selected && choice.tags.contains(&ModelTag::Pending))
    );
    assert!(
        pending
            .iter()
            .any(|choice| choice.tags.contains(&ModelTag::Active)
                && choice.target
                    == Some(ModelChoiceTarget::Configured(SeatModelRoute {
                        route_id: "saved".into()
                    })))
    );
    selection.selection.pending = None;
    for route in &mut settings.route_summaries {
        route.has_credential_metadata = false;
    }
    selection.route_settings = Some(settings.clone());
    let disconnected = choices(&settings, Some(&selection), true, &[]);
    assert!(disconnected.iter().any(|choice| choice.selected
        && choice.disabled
        && choice.tags.contains(&ModelTag::Offline)));
}

#[test]
fn multiple_disconnected_oauth_routes_share_one_generic_connect_action() {
    let settings = HostProviderRouteSettings {
        route_summaries: vec![
            oauth_route_summary(
                "anthropic-route",
                "Anthropic",
                hull_runtime::auth::AuthProvider::Anthropic,
            ),
            oauth_route_summary(
                "openai-route",
                "OpenAI",
                hull_runtime::auth::AuthProvider::OpenAi,
            ),
        ],
        ..HostProviderRouteSettings::default()
    };
    let choices = choices(&settings, None, true, &[]);

    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].label, "Connect a provider to choose a model");
}

#[test]
fn known_disconnected_selection_keeps_its_saved_model_instead_of_generic_copy() {
    let (mut settings, mut selection, _) = selected_catalog_fixture();
    let (route_id, provider_id, provider_name, model) = {
        let route = &mut settings.route_summaries[0];
        route.oauth_provider = Some(hull_runtime::auth::AuthProvider::Anthropic);
        route.has_credential_metadata = false;
        (
            route.id.clone(),
            route.provider_id.clone(),
            route.provider_name,
            route.model.clone(),
        )
    };
    settings.default_route = Some(route_id.clone());
    settings.route_summaries.truncate(1);
    selection.route_settings = Some(settings.clone());
    selection.selection.current = Some(SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
    });
    selection.current_route = hull_runtime::SeatModelRouteStatus::Configured {
        route_id,
        provider_id,
        provider_name: provider_name.to_owned(),
        model: model.clone(),
    };
    let shown = choices(&settings, Some(&selection), true, &[]);

    let saved = shown
        .iter()
        .find(|choice| choice.label == crate::model_display::name(&model) && choice.selected)
        .expect("saved disconnected model");
    assert!(saved.disabled);
    assert!(saved.tags.contains(&ModelTag::Offline));
    assert!(
        shown
            .iter()
            .all(|choice| choice.target != Some(ModelChoiceTarget::OpenSettings))
    );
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
            revision: 1,
            current: Some(SeatModelRoute {
                route_id: catalog.as_str().to_owned(),
            }),
            pending: None,
            pending_failed: false,
        },
        route_settings: Some(settings.clone()),
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: catalog.clone(),
            provider_id: "catalog-large".to_owned(),
            provider_name: "OpenAI-compatible".to_owned(),
            model: "mock-chat-large".to_owned(),
        },
        pending_route: None,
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

#[test]
fn picker_shows_discovered_models_once_and_groups_them_by_provider() {
    let (settings, selection, models) = selected_catalog_fixture();
    let available_choices = choices(&settings, Some(&selection), true, &models);
    for model in ["mock-chat", "mock-chat-large", "mock-chat-mini"] {
        let matching = available_choices
            .iter()
            .filter(|choice| choice.label == crate::model_display::name(model))
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 1);
        assert!(matches!(
            &matching[0].target,
            Some(ModelChoiceTarget::Catalog { .. })
        ));
    }
    let first_discovered = available_choices
        .iter()
        .find(|choice| choice.label == "Mock Chat")
        .expect("discovered provider model");
    assert_eq!(
        available_choices
            .iter()
            .filter(|choice| choice.heading.as_deref() == Some("OpenAI-compatible"))
            .count(),
        1,
        "configured and discovered models share one provider heading"
    );
    assert_eq!(first_discovered.heading, None);
    assert!(matches!(
        &first_discovered.target,
        Some(ModelChoiceTarget::Catalog { .. })
    ));
    let selected = available_choices
        .iter()
        .find(|choice| choice.label == "Mock Chat Large")
        .expect("selected catalog model");
    assert!(selected.selected);
    let custom = available_choices
        .iter()
        .find(|choice| choice.label == "Mock Chat Custom")
        .expect("configured model absent from discovery");
    assert!(matches!(
        &custom.target,
        Some(ModelChoiceTarget::Configured(_))
    ));
    let offline = choices(&settings, Some(&selection), true, &[]);
    let custom = offline
        .iter()
        .find(|choice| choice.label == "Mock Chat Large")
        .expect("configured custom model without discovery");
    assert!(matches!(
        &custom.target,
        Some(ModelChoiceTarget::Configured(_))
    ));
}

#[test]
fn configured_and_discovered_choices_stay_in_their_provider_group() {
    let (mut settings, selection, mut models) = selected_catalog_fixture();
    let other = RouteId::from("other");
    let mut route = configured_summary(other.clone(), "other", None, "other-model");
    route.provider_name = "Anthropic";
    settings.route_summaries.push(route);
    models.extend(catalog_models([(other, "other-model-new".to_owned())]));
    let choices = choices(&settings, Some(&selection), true, &models);
    let headings = choices
        .iter()
        .filter_map(|choice| choice.heading.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(headings, ["Anthropic", "OpenAI-compatible"]);
    let custom = choices
        .iter()
        .position(|choice| choice.label == "Mock Chat Custom")
        .unwrap();
    let discovered = choices
        .iter()
        .position(|choice| choice.label == "Mock Chat")
        .unwrap();
    assert!(
        custom < discovered,
        "configured rows keep their order before discovered rows"
    );
    assert!(
        choices[custom + 1..=discovered]
            .iter()
            .all(|choice| choice.heading.is_none())
    );
}

fn pending_fixture() -> (HostProviderRouteSettings, SeatModelSelectionView) {
    let route_id = RouteId::from("openai:standard");
    let current = ConfiguredRouteSummary {
        id: RouteId::from("openai:current"),
        enabled: true,
        provider_id: "openai".to_owned(),
        credential_route: None,
        model: "gpt-current".to_owned(),
        provider_name: "OpenAI",
        oauth_provider: None,
        supports_effort: true,
        allows_keyless: false,
        has_credential_metadata: false,
    };
    let settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_summaries: vec![
            current.clone(),
            ConfiguredRouteSummary {
                id: route_id.clone(),
                model: "gpt-test".to_owned(),
                ..current
            },
        ],
        ..HostProviderRouteSettings::default()
    };
    let pending = SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
    };
    let selection = SeatModelSelectionView {
        selection: hull_core::SeatModelSelection {
            project: Some(ProjectId::new()),
            seat: SeatId::new(),
            revision: 4,
            current: Some(SeatModelRoute {
                route_id: "openai:current".to_owned(),
            }),
            pending: Some(pending.clone()),
            pending_failed: false,
        },
        route_settings: Some(settings.clone()),
        current_route: hull_runtime::SeatModelRouteStatus::Configured {
            route_id: route_id.clone(),
            provider_id: "openai".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "gpt-test".to_owned(),
        },
        pending_route: Some(hull_runtime::SeatModelRouteStatus::Configured {
            route_id,
            provider_id: "openai".to_owned(),
            provider_name: "OpenAI".to_owned(),
            model: "gpt-test".to_owned(),
        }),
    };

    (settings, selection)
}

#[test]
fn failed_pending_selection_keeps_saved_group_headings_and_marks_only_current() {
    let (settings, mut selection) = pending_fixture();
    selection.selection.pending_failed = true;
    let shown = choices(&settings, Some(&selection), true, &[]);

    assert_eq!(shown[0].heading.as_deref(), Some("OpenAI"));
    let current = shown
        .iter()
        .find(|choice| choice.label == "GPT-Current")
        .expect("current model is shown");
    assert!(current.selected);
    assert_eq!(current.tags, [ModelTag::Active]);
    let failed = shown
        .iter()
        .find(|choice| choice.label == "GPT-Test")
        .expect("failed pending model remains available");
    assert!(!failed.selected);
    assert!(failed.tags.is_empty());
    assert!(
        shown
            .iter()
            .all(|choice| { !matches!(choice.target, Some(ModelChoiceTarget::Catalog { .. })) })
    );
}

fn menu_status(choices: Vec<ModelPickerChoice>) -> crate::composer_pill::ComposerStatus {
    crate::composer_pill::ComposerStatus {
        input_label: "Work".into(),
        model: "OpenAI · gpt-current".into(),
        model_chip_state: crate::composer_pill::ModelChipState::Ready,
        model_choices: choices,
        model_menu_open: true,
        ..Default::default()
    }
}

fn menu_composer(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<crate::composer_pill::Composer>,
    pending: Vec<ModelPickerChoice>,
) -> crate::composer_pill::Composer {
    use crate::composer_pill::{Composer, ComposerConfig};
    use gpui::AppContext as _;
    use gpui_component::input::TextareaState;
    let editor = cx.new(|cx| TextareaState::new(window, cx));
    let mut composer = Composer::new(
        ComposerConfig {
            id_prefix: "failed-model-test",
            send_label: "Send",
            empty_send_label: "Write work",
            max_width: 720.,
            show_routine: false,
            show_schedule: false,
            show_model_chip: true,
            provider_sign_in: true,
            reserve_model_status_line: false,
        },
        editor,
        None,
        cx,
    );
    composer.set_status(menu_status(pending), cx);
    composer
}

#[gpui::test]
fn mounted_menu_distinguishes_pending_from_failed_selection(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (settings, mut selection) = pending_fixture();
    let pending = choices(&settings, Some(&selection), false, &[]);
    assert!(pending[1].selected);
    assert_eq!(pending[1].tags, [ModelTag::Pending]);
    assert!(
        !pending[1].label.contains("applies next turn"),
        "the state is a tag now, not label text"
    );
    let (composer, window) = cx.add_window_view(|window, cx| menu_composer(window, cx, pending));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot
                    .label()
                    .is_some_and(|label| label.contains("applies next turn")))
        );
    });
    selection.selection.pending_failed = true;
    let failed = choices(&settings, Some(&selection), false, &[]);
    assert!(failed[0].selected);
    assert!(!failed[1].selected);
    assert_eq!(failed[1].label, "GPT-Test");
    assert!(
        failed
            .iter()
            .all(|choice| !choice.label.contains("applies next turn"))
    );
    window.update(|window, cx| {
        composer.update(cx, |composer, cx| {
            composer.set_status(menu_status(failed), cx)
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .all(|snapshot| snapshot
                    .label()
                    .is_none_or(|label| !label.contains("change failed")))
        );
    });
}

#[test]
fn picker_marks_pending_selection_after_route_settings_change() {
    let (settings, selection) = pending_fixture();
    let pending = selection.selection.pending.clone().unwrap();
    let choices = choices(&settings, Some(&selection), false, &[]);

    assert!(!choices[0].selected);
    assert!(choices[1].selected);
    assert_eq!(
        choices[1].target,
        Some(ModelChoiceTarget::Configured(pending))
    );
    assert_eq!(choices[1].label, "GPT-Test");

    let mut changed_settings = settings;
    changed_settings.default_route = Some(RouteId::from("openai:current"));
    let changed_choices = super::choices(&changed_settings, Some(&selection), false, &[]);
    assert!(changed_choices[1].selected);
}
