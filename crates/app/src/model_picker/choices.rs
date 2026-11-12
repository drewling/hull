use hull_core::{SeatModelRoute, SeatModelSelectionOutcome, SeatModelTarget};
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, SeatModelSelectionView};

use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice};

pub(super) fn choices(
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
    include_catalog: bool,
) -> Vec<ModelPickerChoice> {
    let failed = selection.and_then(|view| {
        (view.selection.outcome == Some(SeatModelSelectionOutcome::Failed))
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
    let default = settings.default_route.as_ref().and_then(|route| {
        settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
    });
    let mut choices = vec![ModelPickerChoice {
        heading: None,
        label: "Auto".to_owned(),
        detail: default.map_or_else(
            || "No default model configured".to_owned(),
            |route| format!("Uses the default model: {}", route.model),
        ),
        target: Some(ModelChoiceTarget::Configured(SeatModelTarget::HostDefault)),
        selected: selected.is_some_and(|selected| *selected == SeatModelTarget::HostDefault),
        disabled_reason: default
            .is_none_or(|route| route.oauth_provider.is_some() && !route.has_credential_metadata)
            .then(|| "Connect a provider first".to_owned()),
    }];

    choices.extend(provider_choices(settings, selected, include_catalog));
    annotate_choices(&mut choices, settings, selection, selected, failed);
    choices
}

fn annotate_choices(
    choices: &mut Vec<ModelPickerChoice>,
    settings: &HostProviderRouteSettings,
    selection: Option<&SeatModelSelectionView>,
    selected: Option<&SeatModelTarget>,
    failed: Option<&SeatModelTarget>,
) {
    if failed.is_none() && selection.is_some_and(|view| view.selection.pending.is_some()) {
        for choice in choices.iter_mut() {
            if choice.selected {
                choice.label.push_str(" · applies next turn");
            }
        }
    }

    if let Some(failed) = failed {
        for choice in choices.iter_mut() {
            if choice.target.as_ref() == Some(&ModelChoiceTarget::Configured(failed.clone())) {
                choice.label.push_str(" · change failed");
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
        choices.insert(1, ModelPickerChoice {
            heading: None,
            label: "Saved model was removed".to_owned(),
            detail: "Choose another configured model".to_owned(),
            target: None,
            selected: true,
            disabled_reason: Some("The saved model was removed".to_owned()),
        });
    }
}

fn provider_choices(
    settings: &HostProviderRouteSettings,
    selected: Option<&SeatModelTarget>,
    include_catalog: bool,
) -> Vec<ModelPickerChoice> {
    if include_catalog && settings.route_summaries.is_empty() {
        return ["OpenAI", "Anthropic"]
            .into_iter()
            .map(|provider| connect_choice(provider, true))
            .collect();
    }
    let mut groups: std::collections::BTreeMap<&str, Vec<&ConfiguredRouteSummary>> =
        std::collections::BTreeMap::new();
    for route in &settings.route_summaries {
        groups.entry(route.provider_name).or_default().push(route);
    }
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(name, routes)| {
        (
            routes
                .iter()
                .all(|route| route.oauth_provider.is_some() && !route.has_credential_metadata),
            *name,
        )
    });
    let mut choices = Vec::new();
    for (provider_name, routes) in groups {
        if include_catalog
            && routes
                .iter()
                .all(|route| route.oauth_provider.is_some() && !route.has_credential_metadata)
        {
            choices.extend(signed_out_choices(
                provider_name,
                &routes,
                selected,
                settings,
            ));
            continue;
        }
        for (index, route) in routes.iter().enumerate() {
            let target = SeatModelTarget::Explicit(SeatModelRoute {
                route_id: route.id.as_str().to_owned(),
            });
            choices.push(ModelPickerChoice {
                heading: (include_catalog && index == 0).then(|| provider_name.to_owned()),
                label: route.model.clone(),
                detail: route_detail(route),
                selected: selected.is_some_and(|selected| selected == &target),
                target: Some(ModelChoiceTarget::Configured(target)),
                disabled_reason: (route.oauth_provider.is_some() && !route.has_credential_metadata)
                    .then(|| "Connect this provider first".to_owned()),
            });
        }
        if include_catalog && settings.route_source.is_some() {
            choices.extend(catalog_choices(provider_name, &routes));
        }
    }
    choices
}

fn signed_out_choices(
    provider: &str,
    routes: &[&ConfiguredRouteSummary],
    selected: Option<&SeatModelTarget>,
    settings: &HostProviderRouteSettings,
) -> Vec<ModelPickerChoice> {
    let saved = routes.iter().find(|route| match selected {
        Some(SeatModelTarget::Explicit(saved)) => saved.route_id == route.id.as_str(),
        Some(SeatModelTarget::HostDefault) => settings.default_route.as_ref() == Some(&route.id),
        None => false,
    });
    let mut choices = Vec::new();
    if let Some(route) = saved {
        choices.push(ModelPickerChoice {
            heading: Some(provider.to_owned()),
            label: route.model.clone(),
            detail: route_detail(route),
            target: Some(ModelChoiceTarget::Configured(SeatModelTarget::Explicit(
                SeatModelRoute {
                    route_id: route.id.as_str().to_owned(),
                },
            ))),
            selected: true,
            disabled_reason: Some("Connect this provider first".to_owned()),
        });
    }
    choices.push(connect_choice(provider, saved.is_none()));
    choices
}

fn connect_choice(provider: &str, show_heading: bool) -> ModelPickerChoice {
    ModelPickerChoice {
        heading: show_heading.then(|| provider.to_owned()),
        label: format!("Connect {provider}"),
        detail: "No saved sign-in".to_owned(),
        target: Some(ModelChoiceTarget::OpenSettings),
        selected: false,
        disabled_reason: None,
    }
}

fn catalog_choices(
    provider_name: &str,
    routes: &[&ConfiguredRouteSummary],
) -> Vec<ModelPickerChoice> {
    let provider = match provider_name {
        "OpenAI" => "openai",
        "Anthropic" => "anthropic",
        _ => return Vec::new(),
    };
    let mut choices = Vec::new();
    for base in routes.iter().filter(|route| {
        route.credential_route.is_none()
            && (route.oauth_provider.is_none() || route.has_credential_metadata)
    }) {
        let mut first = true;
        for model in hull_runtime::catalog_models(provider) {
            if routes.iter().any(|route| {
                route.model == model.id
                    && (route.id == base.id || route.credential_route.as_ref() == Some(&base.id))
            }) {
                continue;
            }
            choices.push(ModelPickerChoice {
                heading: first.then(|| "More models".to_owned()),
                label: model.id.to_owned(),
                detail: format!("{provider_name} · Availability not checked"),
                target: Some(ModelChoiceTarget::Catalog {
                    source_route: base.id.clone(),
                    model: model.id.to_owned(),
                }),
                selected: false,
                disabled_reason: None,
            });
            first = false;
        }
    }
    choices
}

fn route_detail(route: &ConfiguredRouteSummary) -> String {
    let provider = match route.provider_name {
        "OpenAI" => "openai",
        "Anthropic" => "anthropic",
        _ => return format!("{} · Custom model", route.provider_name),
    };
    match hull_runtime::catalog_models(provider)
        .into_iter()
        .find(|model| model.id == route.model)
    {
        Some(model) => format!(
            "{} · {}K context",
            route.provider_name,
            model.context_window_tokens / 1_000
        ),
        None => format!("{} · Custom model", route.provider_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ContentHash, ProjectId, ProjectRelativePath, SeatId, SourceRevision};
    use hull_runtime::RouteId;

    #[test]
    fn catalog_choices_are_selectable_only_for_available_or_unverified_sources() {
        let models = hull_runtime::catalog_models("openai");
        let base_model = models.first().expect("default catalog model").id;
        let other_model = models.get(1).expect("another catalog model").id;
        let source = SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").unwrap(),
            ContentHash::sha256(b"config"),
        );
        let mut settings = HostProviderRouteSettings {
            default_route: Some(RouteId::from("base")),
            route_source: Some(source),
            route_summaries: vec![ConfiguredRouteSummary {
                id: RouteId::from("base"),
                provider_id: "base-provider".into(),
                credential_route: None,
                model: base_model.into(),
                provider_name: "OpenAI",
                oauth_provider: Some(hull_runtime::auth::AuthProvider::OpenAi),
                has_credential_metadata: true,
            }],
            ..HostProviderRouteSettings::default()
        };
        let shown = choices(&settings, None, true);
        let candidate = shown
            .iter()
            .find(|choice| choice.label == other_model)
            .expect("catalog candidate");
        assert!(candidate.disabled_reason.is_none());
        assert!(candidate.detail.contains("Availability not checked"));
        assert!(matches!(
            candidate.target,
            Some(ModelChoiceTarget::Catalog { .. })
        ));
        settings.route_summaries[0].has_credential_metadata = false;
        let signed_out = choices(&settings, None, true);
        assert!(
            !signed_out
                .iter()
                .any(|choice| matches!(choice.target, Some(ModelChoiceTarget::Catalog { .. })))
        );
        assert!(
            signed_out
                .iter()
                .any(|choice| choice.label == "Connect OpenAI" && choice.disabled_reason.is_none())
        );
        assert!(signed_out[0].disabled_reason.is_some());
        let selected = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: "base".to_owned(),
        });
        let saved = provider_choices(&settings, Some(&selected), true);
        assert!(
            saved.iter().any(|choice| choice.label == base_model
                && choice.selected
                && choice.disabled_reason.is_some()),
            "saved choice remains visible after sign out"
        );
        assert!(
            !choices(&settings, None, false)
                .iter()
                .any(|choice| matches!(choice.target, Some(ModelChoiceTarget::Catalog { .. })))
        );
    }

    fn pending_fixture() -> (HostProviderRouteSettings, SeatModelSelectionView) {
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
                credential_route: None,
                model: "gpt-test".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                has_credential_metadata: false,
            }],
            ..HostProviderRouteSettings::default()
        };
        let pending = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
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

        (settings, selection)
    }

    fn menu_status(choices: Vec<ModelPickerChoice>) -> crate::composer_pill::ComposerStatus {
        crate::composer_pill::ComposerStatus {
            input_label: "Work".into(),
            model: "Auto".into(),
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
        use crate::composer_pill::{Composer, ComposerConfig, ComposerFocusMode};
        use gpui::AppContext as _;
        use gpui_component::input::TextareaState;
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let mut composer = Composer::new(
            ComposerConfig {
                id_prefix: "failed-model-test",
                title: None,
                show_examples: false,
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
                focus_mode: ComposerFocusMode::Inline,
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
        let pending = choices(&settings, Some(&selection), false);
        assert!(pending[1].selected);
        assert!(pending[1].label.contains("applies next turn"));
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
        selection.selection.outcome = Some(SeatModelSelectionOutcome::Failed);
        let failed = choices(&settings, Some(&selection), false);
        assert!(failed[0].selected);
        assert!(!failed[1].selected);
        assert!(failed[1].label.contains("change failed"));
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
                    .any(|snapshot| snapshot
                        .label()
                        .is_some_and(|label| label.contains("change failed")))
            );
        });
    }

    #[test]
    fn picker_marks_pending_selection_after_route_settings_change() {
        let (settings, selection) = pending_fixture();
        let pending = selection.selection.pending.clone().unwrap();
        let choices = choices(&settings, Some(&selection), false);

        assert!(!choices[0].selected);
        assert!(choices[1].selected);
        assert_eq!(
            choices[1].target,
            Some(ModelChoiceTarget::Configured(pending))
        );
        assert_eq!(choices[1].detail, "OpenAI · Custom model");

        let mut changed_settings = settings;
        changed_settings.route_source = Some(SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").expect("valid path"),
            ContentHash::sha256(b"config-v2"),
        ));
        let changed_choices = super::choices(&changed_settings, Some(&selection), false);
        assert!(changed_choices[1].selected);
    }
}
