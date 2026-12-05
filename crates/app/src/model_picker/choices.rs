//! Turns the saved selection, the configured routes and the discovered catalogs into menu rows.
use std::collections::{BTreeMap, HashMap, HashSet};

use hull_core::SeatModelRoute;
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, SeatModelSelectionView};

use super::DiscoveredModel;
use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice};

/// A model is the same model whichever configured route lists it: its credentials and its name.
type ModelIdentity = (String, String);

fn identity(route: &ConfiguredRouteSummary, model: &str) -> ModelIdentity {
    let source = route.credential_route.as_ref().unwrap_or(&route.id);
    (source.as_str().to_owned(), model.to_owned())
}

fn signed_out(route: &ConfiguredRouteSummary) -> bool {
    route.oauth_provider.is_some() && !route.has_credential_metadata
}

fn route_display_names(settings: &HostProviderRouteSettings) -> HashMap<String, String> {
    let mut ordinals = BTreeMap::new();
    settings
        .route_summaries
        .iter()
        .map(|route| {
            let ordinal = ordinals.entry(route.provider_name).or_insert(0_usize);
            *ordinal += 1;
            (
                route.id.as_str().to_owned(),
                format!("{} {ordinal}", route.provider_name),
            )
        })
        .collect()
}

pub(super) fn choices(
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
    discovered: &[DiscoveredModel],
) -> Vec<ModelPickerChoice> {
    let saved = selection.map(|view| &view.selection);
    let failed = saved.is_some_and(|saved| saved.pending_failed);
    let pending = saved
        .and_then(|saved| saved.pending.as_ref())
        .filter(|_| !failed);
    let current = saved.and_then(|saved| saved.current.as_ref());
    let selected = pending.or(current);
    let summaries = &settings.route_summaries;
    let is_route = |target: Option<&SeatModelRoute>, route: &ConfiguredRouteSummary| {
        target.is_some_and(|target| target.route_id == route.id.as_str())
    };
    // Nothing connected and nothing saved: the only useful row says how to connect.
    if !settings.provider_config_unavailable
        && selected.is_none()
        && summaries.iter().all(signed_out)
    {
        return vec![ModelPickerChoice {
            heading: Some(super::NO_PROVIDER_HEADING.to_owned()),
            label: "Connect a provider to choose a model".to_owned(),
            target: Some(ModelChoiceTarget::OpenSettings),
            ..Default::default()
        }];
    }
    let names = route_display_names(settings);
    let selected_identity = summaries
        .iter()
        .find(|route| is_route(selected, route))
        .map(|route| identity(route, &route.model));
    let mut groups: BTreeMap<(bool, &'static str), Vec<ModelPickerChoice>> = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut catalog_rows = Vec::new();
    for found in discovered {
        let Some(route) = summaries.iter().find(|route| route.id == found.route_id) else {
            continue;
        };
        let key = identity(route, &found.model.id);
        let hidden_by_disabled_route = summaries
            .iter()
            .any(|other| !other.enabled && identity(other, &other.model) == key);
        if signed_out(route) || hidden_by_disabled_route || !seen.insert(key.clone()) {
            continue;
        }
        catalog_rows.push((
            route.provider_name,
            ModelPickerChoice {
                label: crate::model_display::label(
                    &found.model.id,
                    found.model.display_name.as_deref(),
                ),
                route_label: names.get(route.id.as_str()).cloned(),
                selected: Some(&key) == selected_identity.as_ref(),
                target: Some(ModelChoiceTarget::Catalog {
                    source_route: route.credential_route.clone().unwrap_or(route.id.clone()),
                    model: found.model.id.clone(),
                }),
                ..Default::default()
            },
        ));
    }
    let selected_listed = selected_identity
        .as_ref()
        .is_some_and(|key| seen.contains(key));
    seen.extend(selected_identity);
    for route in summaries {
        let is_selected = is_route(selected, route);
        let is_current = is_route(current, route);
        let key = identity(route, &route.model);
        let listed = if is_selected {
            !selected_listed
        } else if is_current {
            true
        } else {
            route.enabled && !signed_out(route) && seen.insert(key)
        };
        if listed {
            groups
                .entry((signed_out(route), route.provider_name))
                .or_default()
                .push(ModelPickerChoice {
                    label: crate::model_display::label(&route.model, None),
                    route_label: names.get(route.id.as_str()).cloned(),
                    selected: is_selected,
                    disabled: !route.enabled || signed_out(route),
                    target: Some(ModelChoiceTarget::Configured(SeatModelRoute {
                        route_id: route.id.as_str().to_owned(),
                    })),
                    ..Default::default()
                });
        }
    }
    for (provider, row) in catalog_rows {
        groups.entry((false, provider)).or_default().push(row);
    }
    let mut rows = Vec::new();
    for ((_, provider), mut group) in groups {
        if let Some(first) = group.first_mut() {
            first.heading = Some(provider.to_owned());
        }
        rows.extend(group);
    }
    rows
}

#[cfg(test)]
mod tests;
