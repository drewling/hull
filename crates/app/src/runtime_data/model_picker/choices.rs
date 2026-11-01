use hull_core::{SeatModelRoute, SeatModelTarget};
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, SeatModelSelectionView};

use crate::composer_pill::ModelPickerChoice;

pub(super) fn choices(
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
) -> Vec<ModelPickerChoice> {
    let selected = selection.map(|selection| {
        selection
            .selection
            .pending
            .as_ref()
            .unwrap_or(&selection.selection.current)
    });
    let default = settings.default_route.as_ref().and_then(|route| {
        settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
    });
    let mut choices = vec![ModelPickerChoice {
        label: "Auto (provider fallback)".to_owned(),
        detail: default.map_or_else(
            || "Uses the configured host default".to_owned(),
            route_detail,
        ),
        target: Some(SeatModelTarget::HostDefault),
        selected: selected.is_some_and(|selected| *selected == SeatModelTarget::HostDefault),
        disabled_reason: default
            .is_none()
            .then(|| "No host default route configured".to_owned()),
    }];

    for route in &settings.route_summaries {
        let target = settings.route_source.as_ref().map(|source_revision| {
            SeatModelTarget::Explicit(SeatModelRoute {
                route_id: route.id.as_str().to_owned(),
                source_revision: source_revision.clone(),
            })
        });
        choices.push(ModelPickerChoice {
            label: route.model.clone(),
            detail: route_detail(route),
            selected: target
                .as_ref()
                .is_some_and(|target| selected.is_some_and(|selected| selected == target)),
            target,
            disabled_reason: settings
                .route_source
                .is_none()
                .then(|| "Provider route configuration is unavailable".to_owned()),
        });
    }

    if selection.is_some_and(|selection| {
        matches!(
            selection.selection.pending.as_ref().unwrap_or(&selection.selection.current),
            SeatModelTarget::Explicit(route)
                if !settings.route_summaries.iter().any(|summary| summary.id.as_str() == route.route_id)
                    || settings.route_source.as_ref() != Some(&route.source_revision)
        )
    }) {
        choices.push(ModelPickerChoice {
            label: "Saved model unavailable".to_owned(),
            detail: "The saved provider route was removed or its configuration changed".to_owned(),
            target: None,
            selected: true,
            disabled_reason: Some("Choose another configured model".to_owned()),
        });
    }

    choices
}

fn route_detail(route: &ConfiguredRouteSummary) -> String {
    format!("{} · {}", route.provider_name, route.id.as_str())
}

#[cfg(test)]
mod tests {
    
    
    


}
