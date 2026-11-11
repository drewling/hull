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
            .then(|| "No default model yet. Sign in under Settings, then pick one".to_owned()),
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
                .then(|| "Model setup could not load. Reopen Hull to retry".to_owned()),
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
    use super::*;
    use hull_core::{ContentHash, ProjectId, ProjectRelativePath, SeatId, SourceRevision};
    use hull_runtime::RouteId;

    #[test]
    fn picker_marks_pending_selection_and_preserves_explicit_route_revision() {
        let source = SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").expect("valid path"),
            ContentHash::sha256(b"config-v1"),
        );
        let route_id = RouteId::from("openai:standard");
        let settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            route_source: Some(source.clone()),
            route_summaries: vec![ConfiguredRouteSummary {
                id: route_id.clone(),
                provider_id: "openai".to_owned(),
                model: "gpt-test".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                authentication_configured: false,
            }],
            ..HostProviderRouteSettings::default()
        };
        let pending = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
            source_revision: source.clone(),
        });
        let selection = SeatModelSelectionView {
            selection: hull_core::SeatModelSelection {
                project: ProjectId::new(),
                seat: SeatId::new(),
                revision: 4,
                current: SeatModelTarget::HostDefault,
                pending: Some(pending.clone()),
                outcome: Some(hull_core::SeatModelSelectionOutcome::Pending),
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

        let choices = choices(&settings, Some(&selection));

        assert!(!choices[0].selected);
        assert!(choices[1].selected);
        assert_eq!(choices[1].target, Some(pending));
        assert_eq!(choices[1].detail, "OpenAI · openai:standard");

        // A route with the same name but a changed source must not silently
        // replace the saved, pinned selection.
        let mut changed_settings = settings;
        changed_settings.route_source = Some(SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").expect("valid path"),
            ContentHash::sha256(b"config-v2"),
        ));
        let changed_choices = super::choices(&changed_settings, Some(&selection));
        assert!(!changed_choices[1].selected);
        let saved = changed_choices.last().expect("unavailable saved route");
        assert!(saved.selected);
        assert!(saved.target.is_none());
        assert!(saved.disabled_reason.is_some());
    }
}
