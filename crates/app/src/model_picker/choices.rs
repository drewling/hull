use std::collections::{BTreeMap, HashMap, HashSet};

use hull_core::{SeatModelRoute, SeatModelTarget};
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, SeatModelSelectionView};

use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice, ModelTag};

type ModelIdentity = (String, String);

pub(super) fn choices(
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
    include_catalog: bool,
    discovered_models: &[(hull_runtime::RouteId, String)],
) -> Vec<ModelPickerChoice> {
    let failed = selection.and_then(|view| {
        view.selection
            .pending_failed
            .then_some(view.selection.pending.as_ref())
            .flatten()
    });
    let selected = selection.map(|view| {
        if failed.is_some() {
            &view.selection.current
        } else {
            view.selection
                .pending
                .as_ref()
                .unwrap_or(&view.selection.current)
        }
    });
    let selected_discovered =
        selected.and_then(|selected| selected_discovered_identity(settings, selected));
    let route_display_names = route_display_names(settings);
    let discovered = if include_catalog {
        discovered_choices(
            settings,
            discovered_models,
            selected_discovered.as_ref(),
            &route_display_names,
        )
    } else {
        Vec::new()
    };
    let discovered_identities = discovered
        .iter()
        .filter_map(|choice| match &choice.target {
            Some(ModelChoiceTarget::Catalog {
                source_route,
                model,
            }) => Some((source_route.as_str().to_owned(), model.clone())),
            _ => None,
        })
        .collect();
    let mut choices = provider_choices(
        settings,
        (selected, selection.map(|view| &view.selection.current)),
        include_catalog,
        &discovered_identities,
        &route_display_names,
    );
    choices.extend(discovered);
    annotate_choices(&mut choices, settings, selection, selected, failed);
    if include_catalog {
        retain_latest_models(&mut choices, settings, selected);
    }
    choices
}

fn retain_latest_models(
    choices: &mut Vec<ModelPickerChoice>,
    settings: &HostProviderRouteSettings,
    selected: Option<&SeatModelTarget>,
) {
    let identity = |choice: &ModelPickerChoice| {
        let (route_id, model) = match choice.target.as_ref()? {
            ModelChoiceTarget::Configured(SeatModelTarget::Explicit(route)) => {
                let summary = settings
                    .route_summaries
                    .iter()
                    .find(|item| item.id.as_str() == route.route_id)?;
                (summary.id.as_str(), summary.model.as_str())
            }
            ModelChoiceTarget::Catalog {
                source_route,
                model,
            } => (source_route.as_str(), model.as_str()),
            _ => return None,
        };
        let route = settings
            .route_summaries
            .iter()
            .find(|item| item.id.as_str() == route_id)?;
        Some((route.provider_name.to_owned(), model.to_owned()))
    };
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for choice in choices.iter() {
        if let Some((provider, model)) = identity(choice) {
            groups.entry(provider).or_default().push(model);
        }
    }
    let latest: HashSet<(String, String)> = groups
        .iter()
        .flat_map(|(provider, models)| {
            crate::model_display::latest(models.iter().map(String::as_str))
                .into_iter()
                .map(|model| (provider.clone(), model.to_owned()))
                .collect::<Vec<_>>()
        })
        .collect();
    let selected_route = selected_route_id(settings, selected);
    let mut pending_heading = None;
    choices.retain_mut(|choice| {
        let saved = matches!(&choice.target, Some(ModelChoiceTarget::Configured(SeatModelTarget::Explicit(route))) if Some(route.route_id.as_str()) == selected_route);
        if choice.selected
            || saved
            || choice.tags.contains(&ModelTag::Active)
            || identity(choice).is_none_or(|item| latest.contains(&item))
        {
            if choice.heading.is_none() { choice.heading = pending_heading.take(); } else { pending_heading = None; }
            true
        } else {
            if choice.heading.is_some() { pending_heading = choice.heading.take(); }
            false
        }
    });
}

pub(super) fn route_display_names(settings: &HostProviderRouteSettings) -> HashMap<String, String> {
    let mut ordinals = BTreeMap::new();
    let mut names = HashMap::with_capacity(settings.route_summaries.len());
    for route in &settings.route_summaries {
        let ordinal = ordinals.entry(route.provider_name).or_insert(0_usize);
        *ordinal = ordinal.saturating_add(1);
        names.insert(
            route.id.as_str().to_owned(),
            format!("{} {ordinal}", route.provider_name),
        );
    }
    names
}

fn annotate_choices(
    choices: &mut Vec<ModelPickerChoice>,
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
    selected: Option<&SeatModelTarget>,
    failed: Option<&SeatModelTarget>,
) {
    let running = selection.is_some_and(|view| {
        matches!(
            view.current_route,
            hull_runtime::SeatModelRouteStatus::Configured { .. }
        )
    });
    if failed.is_none() && selection.is_some_and(|view| view.selection.pending.is_some()) {
        // The chosen model applies next turn; the model running now stays marked Active.
        let current =
            selection.map(|view| ModelChoiceTarget::Configured(view.selection.current.clone()));
        for choice in choices.iter_mut() {
            if choice.selected {
                choice.tags.push(ModelTag::Pending);
            } else if running && choice.target == current {
                choice.tags.push(ModelTag::Active);
            }
        }
    } else {
        for choice in choices.iter_mut().filter(|choice| choice.selected) {
            // A saved choice whose provider cannot be used is Offline; otherwise it is the one running.
            if choice.disabled {
                choice.tags.push(ModelTag::Offline);
            } else if running {
                choice.tags.push(ModelTag::Active);
            }
        }
    }

    if let Some(failed) = failed {
        for choice in choices.iter_mut() {
            if choice.target.as_ref() == Some(&ModelChoiceTarget::Configured(failed.clone())) {
                choice.selected = false;
            }
        }
    }

    if selected.is_some_and(|selected| {
        matches!(
            selected,
            SeatModelTarget::Explicit(route)
                if !settings.route_summaries.iter().any(|summary| summary.id.as_str() == route.route_id)
        )
    }) {
        choices.insert(0, ModelPickerChoice {
            heading: None,
            // Same shape as every unavailable saved row: what it was, why, then what to do. The
            // menu appends "· Saved" to the label, so the label must not say "saved" itself.
            label: REMOVED_MODEL_LABEL.to_owned(),
            target: None,
            selected: true,
            disabled_reason: Some("Choose another configured model".to_owned()), ..Default::default() });
    }
}

/// Label of the saved row whose route no longer exists. The menu keys its non-interactive block on it.
pub(crate) const REMOVED_MODEL_LABEL: &str = "Removed model";

fn selected_route_id<'a>(
    settings: &'a HostProviderRouteSettings,
    selected: Option<&'a SeatModelTarget>,
) -> Option<&'a str> {
    match selected? {
        SeatModelTarget::Explicit(route) => Some(route.route_id.as_str()),
        SeatModelTarget::HostDefault => settings.default_route.as_ref().map(|route| route.as_str()),
    }
}

fn selected_discovered_identity(
    settings: &HostProviderRouteSettings,
    selected: &SeatModelTarget,
) -> Option<ModelIdentity> {
    let route_id = selected_route_id(settings, Some(selected))?;
    let route = settings
        .route_summaries
        .iter()
        .find(|route| route.id.as_str() == route_id)?;
    Some(model_identity(route, &route.model))
}

fn model_identity(route: &ConfiguredRouteSummary, model: &str) -> ModelIdentity {
    (
        route
            .credential_route
            .as_ref()
            .unwrap_or(&route.id)
            .as_str()
            .to_owned(),
        model.to_owned(),
    )
}

fn disconnected_action(
    settings: &HostProviderRouteSettings,
    selected: Option<&SeatModelTarget>,
    include_catalog: bool,
) -> Option<ModelPickerChoice> {
    // An unreadable route file is unknown, not evidence that no provider is connected.
    if !include_catalog || settings.provider_config_unavailable {
        return None;
    }
    let selected_route_is_present = selected_route_id(settings, selected).is_some_and(|id| {
        settings
            .route_summaries
            .iter()
            .any(|route| route.id.as_str() == id)
    });
    if matches!(selected, Some(SeatModelTarget::Explicit(_))) && !selected_route_is_present {
        return None;
    }
    if settings.route_summaries.is_empty() {
        return Some(connect_choice());
    }
    if selected_route_is_present || !settings.route_summaries.iter().all(is_disconnected_route) {
        return None;
    }
    Some(connect_choice())
}

fn connect_choice() -> ModelPickerChoice {
    ModelPickerChoice {
        label: "Connect a provider to choose a model".to_owned(),
        target: Some(ModelChoiceTarget::OpenSettings),
        ..Default::default()
    }
}

fn is_disconnected_route(route: &ConfiguredRouteSummary) -> bool {
    route.oauth_provider.is_some() && !route.has_credential_metadata
}

fn provider_choices(
    settings: &HostProviderRouteSettings,
    (selected, current): (Option<&SeatModelTarget>, Option<&SeatModelTarget>),
    include_catalog: bool,
    discovered: &HashSet<ModelIdentity>,
    route_display_names: &HashMap<String, String>,
) -> Vec<ModelPickerChoice> {
    if let Some(choice) = disconnected_action(settings, selected, include_catalog) {
        return vec![choice];
    }
    let mut groups: std::collections::BTreeMap<&str, Vec<&ConfiguredRouteSummary>> =
        std::collections::BTreeMap::new();
    for route in &settings.route_summaries {
        groups.entry(route.provider_name).or_default().push(route);
    }
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    let signed_out = |routes: &[&ConfiguredRouteSummary]| {
        routes.iter().all(|route| is_disconnected_route(route))
    };
    groups.sort_by_key(|(name, routes)| (signed_out(routes), *name));
    let mut choices = Vec::new();
    let mut seen_configured = HashSet::new();
    for (provider_name, routes) in groups {
        let disconnected = include_catalog && signed_out(&routes);
        let mut group_index = 0;
        for route in routes {
            let saved = selected_route_id(settings, selected) == Some(route.id.as_str());
            let current = selected_route_id(settings, current) == Some(route.id.as_str());
            if !route.enabled && !saved && !current {
                continue;
            }
            if disconnected && !saved {
                continue;
            }
            let identity = model_identity(route, &route.model);
            if include_catalog
                && !disconnected
                && (discovered.contains(&identity) || !seen_configured.insert(identity))
            {
                continue;
            }
            let target = SeatModelTarget::Explicit(SeatModelRoute {
                route_id: route.id.as_str().to_owned(),
            });
            choices.push(ModelPickerChoice {
                heading: (include_catalog && group_index == 0).then(|| provider_name.to_owned()),
                label: crate::model_display::name(&route.model),
                route_label: route_display_names.get(route.id.as_str()).cloned(),
                selected: if disconnected {
                    saved
                } else {
                    selected.is_some_and(|selected| selected == &target)
                },
                target: Some(ModelChoiceTarget::Configured(target)),
                disabled: !route.enabled
                    || (route.oauth_provider.is_some() && !route.has_credential_metadata),
                ..Default::default()
            });
            group_index += 1;
        }
    }
    choices
}

fn discovered_choices(
    settings: &HostProviderRouteSettings,
    models: &[(hull_runtime::RouteId, String)],
    selected_discovered: Option<&ModelIdentity>,
    route_display_names: &HashMap<String, String>,
) -> Vec<ModelPickerChoice> {
    let mut seen = HashSet::new();
    let mut choices = Vec::new();
    let mut previous_provider = None;
    for (route_id, model) in models {
        let Some(route) = settings
            .route_summaries
            .iter()
            .find(|route| route.id == *route_id)
        else {
            continue;
        };
        if route.oauth_provider.is_some() && !route.has_credential_metadata {
            continue;
        }
        let identity = model_identity(route, model);
        if settings.route_summaries.iter().any(|configured| {
            !configured.enabled && model_identity(configured, &configured.model) == identity
        }) || !seen.insert(identity.clone())
        {
            continue;
        }
        let source_route = route
            .credential_route
            .clone()
            .unwrap_or_else(|| route.id.clone());
        let heading = (previous_provider != Some(route.provider_name))
            .then(|| route.provider_name.to_owned());
        previous_provider = Some(route.provider_name);
        choices.push(ModelPickerChoice {
            heading,
            label: crate::model_display::name(model),
            route_label: route_display_names.get(route.id.as_str()).cloned(),
            target: Some(ModelChoiceTarget::Catalog {
                source_route,
                model: model.clone(),
            }),
            selected: Some(&identity) == selected_discovered,
            disabled_reason: None,
            ..Default::default()
        });
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ContentHash, ProjectId, ProjectRelativePath, SeatId, SourceRevision};
    use hull_runtime::RouteId;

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
        selection.selection.current = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: base.as_str().to_owned(),
        });
        selection.selection.pending = None;
        let discovered = vec![
            (base.clone(), "model-old".to_owned()),
            (base, "model-new".to_owned()),
        ];
        let shown = choices(&settings, Some(&selection), true, &discovered);
        assert!(!shown.iter().any(|choice| choice.label == "Model Old"));
        selection.selection.current = SeatModelTarget::Explicit(SeatModelRoute {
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
    fn latest_menu_keeps_saved_older_model_and_unchanged_targets() {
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
        selection.selection.current = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
        });
        selection.route_settings = Some(settings.clone());
        let models = vec![
            (route_id.clone(), "model-haiku-4-5".to_owned()),
            (route_id.clone(), "model-haiku-5-5".to_owned()),
            (route_id.clone(), "model-sonnet-5-5".to_owned()),
        ];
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
            !without_selection
                .iter()
                .any(|choice| choice.label == "Model Haiku 4.5")
        );
    }

    #[test]
    fn picker_shows_every_model_discovered_from_connected_routes() {
        let route_id = RouteId::from("openai-primary");
        let settings = HostProviderRouteSettings {
            route_summaries: vec![ConfiguredRouteSummary {
                enabled: true,
                id: route_id.clone(),
                provider_id: "openai-primary".into(),
                credential_route: None,
                model: "gpt-existing".into(),
                provider_name: "OpenAI",
                oauth_provider: Some(hull_runtime::auth::AuthProvider::OpenAi),
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..HostProviderRouteSettings::default()
        };
        let route_names = route_display_names(&settings);
        let offered = discovered_choices(
            &settings,
            &[
                (route_id.clone(), "gpt-offered".to_owned()),
                (route_id.clone(), "gpt-existing".to_owned()),
            ],
            None,
            &route_names,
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
        let route_names = route_display_names(&signed_out);
        assert!(
            discovered_choices(
                &signed_out,
                &[(route_id, "not-connected".to_owned())],
                None,
                &route_names,
            )
            .is_empty()
        );
    }

    #[test]
    fn a_removed_saved_model_row_does_not_repeat_itself() {
        let (settings, mut selection, _) = selected_catalog_fixture();
        selection.selection.current = SeatModelTarget::Explicit(SeatModelRoute {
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
            enabled: true,
            id,
            provider_id: provider_id.to_owned(),
            credential_route,
            model: model.to_owned(),
            provider_name: "OpenAI-compatible",
            oauth_provider: None,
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
            Some(ModelChoiceTarget::Configured(SeatModelTarget::Explicit(route)))
                if route.route_id == first.as_str()
        ));
        assert!(matches!(
            &shown[1].target,
            Some(ModelChoiceTarget::Configured(SeatModelTarget::Explicit(route)))
                if route.route_id == second.as_str()
        ));
        assert!(
            shown
                .iter()
                .all(|choice| !choice.label.contains("019a1b2c"))
        );
        assert_eq!(shown[0].heading, None);
        assert_eq!(shown[1].heading, None);
    }

    fn oauth_route_summary(
        id: &str,
        provider_name: &'static str,
        auth: hull_runtime::auth::AuthProvider,
    ) -> ConfiguredRouteSummary {
        ConfiguredRouteSummary {
            enabled: true,
            id: RouteId::from(id),
            provider_id: id.to_owned(),
            credential_route: None,
            model: "saved-model".to_owned(),
            provider_name,
            oauth_provider: Some(auth),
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
    fn known_disconnected_default_keeps_its_saved_model_instead_of_generic_copy() {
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
        selection.selection.current = SeatModelTarget::HostDefault;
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
        Vec<(RouteId, String)>,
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
                current: SeatModelTarget::Explicit(SeatModelRoute {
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
        let models = [
            (primary.clone(), "mock-chat".to_owned()),
            (primary.clone(), "mock-chat-large".to_owned()),
            (primary.clone(), "mock-chat-mini".to_owned()),
            (catalog.clone(), "mock-chat".to_owned()),
            (catalog.clone(), "mock-chat-large".to_owned()),
            (catalog, "mock-chat-mini".to_owned()),
        ]
        .into();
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
            first_discovered.heading.as_deref(),
            Some("OpenAI-compatible")
        );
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

    fn pending_fixture() -> (HostProviderRouteSettings, SeatModelSelectionView) {
        let source = SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").expect("valid path"),
            ContentHash::sha256(b"config-v1"),
        );
        let route_id = RouteId::from("openai:standard");
        let current = ConfiguredRouteSummary {
            enabled: true,
            id: RouteId::from("openai:current"),
            provider_id: "openai".to_owned(),
            credential_route: None,
            model: "gpt-current".to_owned(),
            provider_name: "OpenAI",
            oauth_provider: None,
            allows_keyless: false,
            has_credential_metadata: false,
        };
        let settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            route_source: Some(source.clone()),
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
        let pending = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
        });
        let selection = SeatModelSelectionView {
            selection: hull_core::SeatModelSelection {
                project: Some(ProjectId::new()),
                seat: SeatId::new(),
                revision: 4,
                current: SeatModelTarget::Explicit(SeatModelRoute {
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
            shown.iter().all(|choice| {
                !matches!(choice.target, Some(ModelChoiceTarget::Catalog { .. }))
            })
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
                input_size: crate::theme::COMPOSER_INPUT_SIZE,
                send_label: "Send",
                empty_send_label: "Write work",
                max_width: 720.,
                show_routine: false,
                show_schedule: false,
                retry_button: false,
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
        let (composer, window) =
            cx.add_window_view(|window, cx| menu_composer(window, cx, pending));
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
        changed_settings.route_source = Some(SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").expect("valid path"),
            ContentHash::sha256(b"config-v2"),
        ));
        let changed_choices = super::choices(&changed_settings, Some(&selection), false, &[]);
        assert!(changed_choices[1].selected);
    }
}
