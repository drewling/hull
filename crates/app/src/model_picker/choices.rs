//! Turns the saved selection, enabled Settings models and safe live OpenAI candidates into menu
//! rows.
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
    let selected = saved.and_then(|saved| saved.current.as_ref());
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
    let mut groups: BTreeMap<(bool, &'static str), Vec<ModelPickerChoice>> = BTreeMap::new();
    let mut seen = HashSet::new();
    let configured: HashSet<_> = summaries
        .iter()
        .map(|route| identity(route, &route.model))
        .collect();
    seen.extend(
        summaries
            .iter()
            .find(|route| is_route(selected, route))
            .map(|route| identity(route, &route.model)),
    );
    // Settings → Providers decides which models are offered: a route exists and is enabled for
    // each model checked there. The saved model stays listed, even when it is no longer enabled.
    for route in summaries {
        let is_selected = is_route(selected, route);
        let key = identity(route, &route.model);
        let listed =
            is_selected || (route.enabled && !signed_out(route) && seen.insert(key.clone()));
        if !listed {
            continue;
        }
        let display_name = discovered
            .iter()
            .find(|found| found.route_id.as_str() == key.0 && found.model.id == key.1)
            .and_then(|found| found.model.display_name.as_deref());
        groups
            .entry((signed_out(route), route.provider_name))
            .or_default()
            .push(ModelPickerChoice {
                label: crate::model_display::label(&route.model, display_name),
                route_label: names.get(route.id.as_str()).cloned(),
                selected: is_selected,
                disabled: !route.enabled || signed_out(route),
                target: Some(ModelChoiceTarget::Configured(SeatModelRoute {
                    route_id: route.id.as_str().to_owned(),
                })),
                ..Default::default()
            });
    }
    let mut rows = Vec::new();
    for ((_, provider), mut group) in groups {
        if let Some(first) = group.first_mut() {
            first.heading = Some(provider.to_owned());
        }
        rows.extend(group);
    }
    // A fresh signed-in OpenAI catalog may contain models which have not yet been enabled in
    // Settings. They are not selectable until that explicit opt-in creates a normal route.
    let mut candidates = Vec::new();
    for found in discovered {
        let Some(route) = summaries.iter().find(|route| route.id == found.route_id) else {
            continue;
        };
        if route.oauth_provider != Some(hull_runtime::auth::AuthProvider::OpenAi)
            || !route.has_credential_metadata
        {
            continue;
        }
        let source = route.credential_route.as_ref().unwrap_or(&route.id);
        let key = (source.as_str().to_owned(), found.model.id.clone());
        if configured.contains(&key) || !seen.insert(key) {
            continue;
        }
        candidates.push(ModelPickerChoice {
            label: crate::model_display::label(
                &found.model.id,
                found.model.display_name.as_deref(),
            ),
            route_label: Some("Availability not checked".to_owned()),
            target: Some(ModelChoiceTarget::ManageDiscovered {
                route: source.as_str().to_owned(),
                model: found.model.id.clone(),
            }),
            ..Default::default()
        });
    }
    if let Some(first) = candidates.first_mut() {
        first.heading = Some("More models".to_owned());
    }
    rows.extend(candidates);
    rows
}

#[cfg(test)]
mod tests;
