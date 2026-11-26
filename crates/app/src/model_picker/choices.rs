use std::collections::{BTreeMap, HashMap, HashSet};

use hull_core::SeatModelRoute;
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
    let selected = selection.and_then(|view| {
        if failed.is_some() {
            view.selection.current.as_ref()
        } else {
            view.selection
                .pending
                .as_ref()
                .or(view.selection.current.as_ref())
        }
    });
    let selected_discovered = selected.and_then(|selected| {
        settings
            .route_summaries
            .iter()
            .find(|route| route.id.as_str() == selected.route_id.as_str())
            .map(|route| model_identity(route, &route.model))
    });
    let route_display_names = route_display_names(settings);
    let (discovered, mut seen_models) = if include_catalog {
        discovered_choices(
            settings,
            discovered_models,
            selected_discovered.as_ref(),
            &route_display_names,
        )
    } else {
        (Vec::new(), HashSet::new())
    };
    let mut choices = provider_choices(
        settings,
        (
            selected,
            selection.and_then(|view| view.selection.current.as_ref()),
        ),
        include_catalog,
        &mut seen_models,
        &route_display_names,
    );
    if include_catalog {
        let mut groups: BTreeMap<String, Vec<ModelPickerChoice>> = BTreeMap::new();
        let mut ungrouped = Vec::new();
        for source in [choices, discovered] {
            let mut provider = None;
            for mut choice in source {
                if let Some(heading) = choice.heading.take() {
                    provider = Some(heading);
                }
                if let Some(provider) = &provider {
                    groups.entry(provider.clone()).or_default().push(choice);
                } else {
                    ungrouped.push(choice);
                }
            }
        }
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by_key(|(provider, _)| {
            let disconnected = settings
                .route_summaries
                .iter()
                .filter(|route| route.provider_name == provider)
                .all(is_disconnected_route);
            (disconnected, provider.clone())
        });
        choices = ungrouped;
        for (provider, mut group) in groups {
            if let Some(first) = group.first_mut() {
                first.heading = Some(provider);
            }
            choices.extend(group);
        }
    } else {
        choices.extend(discovered);
    }
    annotate_choices(&mut choices, settings, selection, selected, failed);
    if include_catalog {
        retain_latest_models(&mut choices, settings, selected);
    }
    choices
}

fn retain_latest_models(
    choices: &mut Vec<ModelPickerChoice>,
    settings: &HostProviderRouteSettings,
    selected: Option<&SeatModelRoute>,
) {
    let identity = |choice: &ModelPickerChoice| {
        let (route_id, model) = match choice.target.as_ref()? {
            ModelChoiceTarget::Configured(route) => {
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
    let selected_route = selected.map(|route| route.route_id.as_str());
    let mut pending_heading = None;
    choices.retain_mut(|choice| {
        let saved = matches!(&choice.target, Some(ModelChoiceTarget::Configured(route)) if Some(route.route_id.as_str()) == selected_route);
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
    selected: Option<&SeatModelRoute>,
    failed: Option<&SeatModelRoute>,
) {
    let running = selection.is_some_and(|view| {
        matches!(
            view.current_route,
            hull_runtime::SeatModelRouteStatus::Configured { .. }
        )
    });
    if failed.is_none() && selection.is_some_and(|view| view.selection.pending.is_some()) {
        // The chosen model applies next turn; the model running now stays marked Active.
        let current = selection.and_then(|view| {
            view.selection
                .current
                .clone()
                .map(ModelChoiceTarget::Configured)
        });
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

    if selected.is_some_and(|route| {
        !settings
            .route_summaries
            .iter()
            .any(|summary| summary.id.as_str() == route.route_id)
    }) {
        choices.insert(
            0,
            ModelPickerChoice {
                heading: None,
                // Same shape as every unavailable saved row: what it was, why, then what to do. The
                // menu appends "· Saved" to the label, so the label must not say "saved" itself.
                label: REMOVED_MODEL_LABEL.to_owned(),
                target: None,
                selected: true,
                disabled_reason: Some("Choose another configured model".to_owned()),
                ..Default::default()
            },
        );
    }
}

/// Label of the saved row whose route no longer exists. The menu keys its non-interactive block on it.
pub(crate) const REMOVED_MODEL_LABEL: &str = "Removed model";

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
    selected: Option<&SeatModelRoute>,
    include_catalog: bool,
) -> Option<ModelPickerChoice> {
    // An unreadable route file is unknown, not evidence that no provider is connected.
    if !include_catalog || settings.provider_config_unavailable {
        return None;
    }
    let selected_route_is_present = selected.is_some_and(|route| {
        let id = route.route_id.as_str();
        settings
            .route_summaries
            .iter()
            .any(|route| route.id.as_str() == id)
    });
    if selected.is_some() && !selected_route_is_present {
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
    (selected, current): (Option<&SeatModelRoute>, Option<&SeatModelRoute>),
    include_catalog: bool,
    seen_models: &mut HashSet<ModelIdentity>,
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
    for (provider_name, routes) in groups {
        let disconnected = include_catalog && signed_out(&routes);
        let mut group_index = 0;
        for route in routes {
            let saved = selected.is_some_and(|selected| selected.route_id == route.id.as_str());
            let current = current.is_some_and(|current| current.route_id == route.id.as_str());
            if !route.enabled && !saved && !current {
                continue;
            }
            if disconnected && !saved {
                continue;
            }
            let identity = model_identity(route, &route.model);
            if include_catalog && !disconnected && !seen_models.insert(identity) {
                continue;
            }
            let target = SeatModelRoute {
                route_id: route.id.as_str().to_owned(),
            };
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
) -> (Vec<ModelPickerChoice>, HashSet<ModelIdentity>) {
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
    (choices, seen)
}

#[cfg(test)]
mod tests;
