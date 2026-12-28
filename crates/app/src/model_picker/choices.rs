//! Turns each account's model list into menu rows, for the chat picker.
use std::collections::{BTreeMap, HashMap};

use hull_core::SeatModelRoute;
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings};

use super::DiscoveredModel;
use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice};

fn signed_out(route: &ConfiguredRouteSummary) -> bool {
    route.oauth_provider.is_some() && !route.has_credential_metadata
}

/// "OpenAI 1", "OpenAI 2": one number for each account of a provider.
fn account_names(settings: &HostProviderRouteSettings) -> HashMap<&str, String> {
    let mut counts = HashMap::<_, usize>::new();
    settings
        .route_summaries
        .iter()
        .map(|account| {
            let count = counts.entry(account.provider_name).or_default();
            *count += 1;
            (
                account.id.as_str(),
                format!("{} {count}", account.provider_name),
            )
        })
        .collect()
}

/// Every model each account lists. `selected` is the seat's account and model, which stays
/// listed when no list has it or its account is signed out. An account with no list yet offers
/// its starting model.
pub(crate) fn choices(
    settings: &HostProviderRouteSettings,
    selected: Option<(&str, &str)>,
    listed: &[&DiscoveredModel],
) -> Vec<ModelPickerChoice> {
    let summaries = &settings.route_summaries;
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
    let names = account_names(settings);
    let mut groups: BTreeMap<(bool, &'static str), Vec<ModelPickerChoice>> = BTreeMap::new();
    for account in summaries {
        let id = account.id.as_str();
        let chosen = selected
            .filter(|(account, _)| *account == id)
            .map(|(_, model)| model)
            .filter(|model| !model.is_empty());
        let mut models: Vec<&str> = Vec::new();
        if !signed_out(account) {
            models.extend(
                listed
                    .iter()
                    .filter(|found| found.route_id == account.id)
                    .map(|found| found.model.id.as_str()),
            );
            if models.is_empty() {
                models.push(&account.model);
            }
            models.retain(|model| !account.hidden_models.iter().any(|hidden| hidden == model));
        }
        if let Some(chosen) = chosen.filter(|chosen| !models.contains(chosen)) {
            models.insert(0, chosen);
        }
        let group = groups
            .entry((signed_out(account), account.provider_name))
            .or_default();
        for model in models {
            group.push(ModelPickerChoice {
                label: crate::model_display::name(model),
                route_label: names.get(id).cloned(),
                model_id: Some(crate::format::without_control_and_bidi(model)),
                selected: chosen == Some(model),
                disabled: signed_out(account),
                // Only the model: the seat keeps its effort and speed.
                target: Some(ModelChoiceTarget::Configured(SeatModelRoute {
                    account: id.to_owned(),
                    model: model.to_owned(),
                    effort: None,
                    speed: None,
                })),
                ..Default::default()
            });
        }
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
