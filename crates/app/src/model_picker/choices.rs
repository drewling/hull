use std::collections::{BTreeMap, HashMap, HashSet};

use hull_core::SeatModelRoute;
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, SeatModelSelectionView};

use super::DiscoveredModel;

use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice};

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
    let mut choices = disconnected_action(settings, selected, include_catalog)
        .into_iter()
        .collect::<Vec<_>>();
    let mut groups = ProviderGroups::new();
    for (provider, choice) in discovered {
        groups.entry((false, provider)).or_default().push(choice);
    }
    for ((_, provider), mut group) in groups {
        if include_catalog && let Some(first) = group.first_mut() {
            first.heading = Some(provider.to_owned());
        }
        choices.extend(group);
    }
    annotate_choices(&mut choices, settings, selected, failed);
    choices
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
    selected: Option<&SeatModelRoute>,
    failed: Option<&SeatModelRoute>,
) {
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
    settings
        .route_summaries
        .iter()
        .all(is_disconnected_route)
        .then(connect_choice)
}

fn connect_choice() -> ModelPickerChoice {
    ModelPickerChoice {
        label: "Manage providers".to_owned(),
        target: Some(ModelChoiceTarget::OpenSettings),
        ..Default::default()
    }
}

fn is_disconnected_route(route: &ConfiguredRouteSummary) -> bool {
    route.oauth_provider.is_some() && !route.has_credential_metadata
}

fn discovered_choices(
    settings: &HostProviderRouteSettings,
    models: &[DiscoveredModel],
    selected_discovered: Option<&ModelIdentity>,
    route_display_names: &HashMap<String, String>,
) -> Vec<(&'static str, ModelPickerChoice)> {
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
        let identity = model_identity(route, model);
        if !seen.insert(identity.clone()) {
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
                target: Some(ModelChoiceTarget::Catalog {
                    source_route,
                    model: model.clone(),
                }),
                selected: Some(&identity) == selected_discovered,
                ..Default::default()
            },
        ));
    }
    choices
}

#[cfg(test)]
mod tests;
