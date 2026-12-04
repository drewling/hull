use std::collections::{BTreeMap, HashMap, HashSet};

use hull_core::SeatModelRoute;
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, SeatModelSelectionView};

use super::{DiscoveredModel, ModelCatalogSource};

use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice, ModelTag};

type ModelIdentity = (String, String);
type ProviderGroups = BTreeMap<(bool, &'static str), Vec<ModelPickerChoice>>;

pub(super) fn choices(
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
    include_catalog: bool,
    discovered_models: &[DiscoveredModel],
) -> Vec<ModelPickerChoice> {
    let saved = selection.map(|view| &view.selection);
    let failed = saved
        .filter(|saved| saved.pending_failed)
        .and_then(|saved| saved.pending.as_ref());
    let selected = saved.and_then(|saved| {
        saved
            .pending
            .as_ref()
            .filter(|_| failed.is_none())
            .or(saved.current.as_ref())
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
    let mut choices = disconnected_action(settings, selected, include_catalog)
        .into_iter()
        .collect::<Vec<_>>();
    let mut groups = if choices.is_empty() {
        provider_choices(
            settings,
            (selected, saved.and_then(|saved| saved.current.as_ref())),
            include_catalog,
            &mut seen_models,
            &route_display_names,
        )
    } else {
        ProviderGroups::new()
    };
    for (provider, choice) in discovered {
        groups.entry((false, provider)).or_default().push(choice);
    }
    for ((_, provider), mut group) in groups {
        if include_catalog && let Some(first) = group.first_mut() {
            first.heading = Some(provider.to_owned());
        }
        choices.extend(group);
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
) -> ProviderGroups {
    let mut groups: BTreeMap<&'static str, Vec<&ConfiguredRouteSummary>> = BTreeMap::new();
    for route in &settings.route_summaries {
        groups.entry(route.provider_name).or_default().push(route);
    }
    let mut choices = ProviderGroups::new();
    let selected_identity = selected.and_then(|saved| {
        settings
            .route_summaries
            .iter()
            .find(|route| route.id.as_str() == saved.route_id)
            .map(|route| model_identity(route, &route.model))
    });
    let selected_discovered = selected_identity
        .as_ref()
        .is_some_and(|id| seen_models.contains(id));
    if include_catalog && let Some(identity) = selected_identity {
        seen_models.insert(identity);
    }
    for (provider_name, routes) in groups {
        let signed_out = routes.iter().copied().all(is_disconnected_route);
        let disconnected = include_catalog && signed_out;
        let group = choices.entry((signed_out, provider_name)).or_default();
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
            if include_catalog
                && !disconnected
                && !seen_models.insert(identity)
                && !(current && !saved)
                && !(saved && !selected_discovered)
            {
                continue;
            }
            let target = SeatModelRoute {
                route_id: route.id.as_str().to_owned(),
            };
            group.push(ModelPickerChoice {
                label: crate::model_display::label(&route.model, None),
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
        }
    }
    choices
}

fn discovered_choices(
    settings: &HostProviderRouteSettings,
    models: &[DiscoveredModel],
    selected_discovered: Option<&ModelIdentity>,
    route_display_names: &HashMap<String, String>,
) -> (
    Vec<(&'static str, ModelPickerChoice)>,
    HashSet<ModelIdentity>,
) {
    let mut seen = HashSet::new();
    let mut choices = Vec::new();
    for discovered in models {
        let Some(route) = settings
            .route_summaries
            .iter()
            .find(|route| route.id == discovered.route_id)
        else {
            continue;
        };
        let model = &discovered.model.id;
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
        choices.push((
            route.provider_name,
            ModelPickerChoice {
                label: crate::model_display::label(model, discovered.model.display_name.as_deref()),
                route_label: route_display_names.get(route.id.as_str()).cloned(),
                tags: match discovered.source {
                    ModelCatalogSource::Live => Vec::new(),
                    ModelCatalogSource::BuiltIn => vec![crate::composer_pill::ModelTag::BuiltIn],
                    ModelCatalogSource::LastRecorded => {
                        vec![crate::composer_pill::ModelTag::LastRecorded]
                    }
                },
                target: Some(ModelChoiceTarget::Catalog {
                    source_route,
                    model: model.clone(),
                }),
                selected: Some(&identity) == selected_discovered,
                ..Default::default()
            },
        ));
    }
    (choices, seen)
}

#[cfg(test)]
mod tests;
