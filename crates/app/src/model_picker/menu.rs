use gpui::Context;
use hull_core::SeatModelRoute;
use hull_runtime::{HostProviderRouteSettings, SeatModelRouteStatus, SeatModelSelectionView};

use super::{MODEL_SELECTION_SAVED_FOR_NEXT_TURN, ModelPicker, choices, has_no_configured_model};
use crate::composer_pill::{
    ModelChipState, ModelChoiceTarget, ModelMenuNotice, ModelPickerChoice, ModelPickerChoiceStyle,
};

impl ModelPicker {
    pub fn chip_state(&self) -> ModelChipState {
        if self.saving || (self.loading && !has_no_configured_model(self.settings.as_ref())) {
            ModelChipState::Loading
        } else if matches!(
            self.menu_notice.as_ref(),
            Some(
                ModelMenuNotice::SelectionUnavailableWithRoutes
                    | ModelMenuNotice::SelectionUnavailableNoRoutes
            )
        ) || (self.selection.is_none()
            && matches!(
                self.menu_notice.as_ref(),
                Some(ModelMenuNotice::ModelDetailsUnavailable)
            ))
            || self.signed_out_model_with_alternative().is_some()
            || has_no_configured_model(self.settings.as_ref())
            || self.selection.as_ref().is_some_and(|selection| {
                matches!(
                    &selection.current_route,
                    SeatModelRouteStatus::Unavailable { .. }
                )
            })
        {
            ModelChipState::Unavailable
        } else {
            ModelChipState::Ready
        }
    }

    pub fn configured_provider(&self) -> Option<&'static str> {
        let selection = self.selection.as_ref()?;
        let SeatModelRouteStatus::Configured {
            route_id,
            provider_id,
            ..
        } = &selection.current_route
        else {
            return None;
        };
        selection
            .route_settings
            .as_ref()?
            .route_summaries
            .iter()
            .find(|route| &route.id == route_id && &route.provider_id == provider_id)
            .map(|route| route.provider_name)
    }

    pub fn label(&self) -> String {
        if matches!(
            self.menu_notice.as_ref(),
            Some(ModelMenuNotice::ModelDetailsUnavailable)
        ) && self.selection.as_ref().is_none_or(|selection| {
            matches!(
                &selection.current_route,
                SeatModelRouteStatus::Unavailable { .. }
            )
        }) {
            return "Model details unavailable".to_owned();
        }
        if matches!(
            self.menu_notice.as_ref(),
            Some(
                ModelMenuNotice::SelectionUnavailableWithRoutes
                    | ModelMenuNotice::SelectionUnavailableNoRoutes
            )
        ) {
            return "Model unavailable".to_owned();
        }
        if self.loading && self.selection.is_none() {
            if has_no_configured_model(self.settings.as_ref()) {
                return "No model".to_owned();
            }
            return "Loading model…".to_owned();
        }
        if self.signed_out_model_with_alternative().is_some() {
            return "Model unavailable".to_owned();
        }
        let Some(selection) = &self.selection else {
            return "Model unknown".to_owned();
        };
        if selection.selection.current.is_none() && selection.selection.pending.is_none() {
            return super::NO_MODEL_SELECTED.to_owned();
        }
        if matches!(
            &selection.current_route,
            SeatModelRouteStatus::Unavailable { .. }
        ) && let Some(label) = selection
            .selection
            .current
            .as_ref()
            .and_then(|route| unavailable_saved_model_label(route, self.settings.as_ref()))
        {
            return label;
        }
        route_label(&selection.current_route)
    }

    pub fn notice(&self) -> Option<String> {
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_CAPTURE_MODEL_SAVED_NEXT_TURN").as_deref() == Ok("1")
            && self
                .data
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            return Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN.to_owned());
        }
        if self.saving {
            return Some("Saving model for the next turn…".to_owned());
        }
        if self.saved_notice_pending {
            return Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN.to_owned());
        }
        self.selection
            .as_ref()
            .and_then(selection_notice)
            .or_else(|| self.status.clone())
    }

    pub fn choices(&self) -> Vec<ModelPickerChoice> {
        let mut choices =
            match self.menu_notice.as_ref() {
                Some(ModelMenuNotice::SelectionUnavailableNoRoutes) => vec![ModelPickerChoice {
                    label: "Retry".to_owned(),
                    target: Some(ModelChoiceTarget::RefreshSelection),
                    style: ModelPickerChoiceStyle::StandaloneAction,
                    ..Default::default()
                }],
                Some(ModelMenuNotice::ModelDetailsUnavailable) => vec![ModelPickerChoice {
                    label: "Refresh model details".to_owned(),
                    target: Some(ModelChoiceTarget::RefreshSelection),
                    style: ModelPickerChoiceStyle::StandaloneAction,
                    ..Default::default()
                }],
                _ => self.settings.as_ref().map_or_else(Vec::new, |settings| {
                    let selection = self.selection.as_ref();
                    let include_catalog = self.include_catalog
                        && !matches!(
                            self.menu_notice.as_ref(),
                            Some(ModelMenuNotice::SelectionUnavailableWithRoutes)
                        );
                    let mut choices = choices::choices(
                        settings,
                        selection,
                        include_catalog,
                        if include_catalog {
                            &self.discovered_models
                        } else {
                            &[]
                        },
                    );
                    let saved_only = matches!(
                        self.menu_notice.as_ref(),
                        Some(ModelMenuNotice::SelectionUnavailableWithRoutes)
                    );
                    let label_saved_groups = saved_only
                        || (!include_catalog
                            && matches!(
                                self.menu_notice.as_ref(),
                                Some(ModelMenuNotice::PendingModelFailed(_))
                            ));
                    let current_provider = self.selection.as_ref().and_then(|selection| {
                        match &selection.current_route {
                            SeatModelRouteStatus::Configured { provider_name, .. } => {
                                Some(provider_name.as_str())
                            }
                            SeatModelRouteStatus::Unavailable { .. } => None,
                        }
                    });
                    for choice in &mut choices {
                        if saved_only {
                            choice.selected = false;
                            choice.disabled = true;
                        }
                        if label_saved_groups
                            && choice.heading.as_deref().is_some_and(|heading| {
                                saved_only || Some(heading) != current_provider
                            })
                            && let Some(heading) = choice.heading.as_mut()
                            && !heading.ends_with(" · saved models")
                        {
                            heading.push_str(" · saved models");
                        }
                    }
                    if matches!(
                        self.menu_notice.as_ref(),
                        Some(ModelMenuNotice::SelectionUnavailableWithRoutes)
                    ) {
                        choices.insert(
                            0,
                            ModelPickerChoice {
                                label: "Can’t confirm the current model.".to_owned(),
                                target: Some(ModelChoiceTarget::RefreshSelection),
                                style: ModelPickerChoiceStyle::InlineRetry,
                                ..Default::default()
                            },
                        );
                    }
                    choices
                }),
            };
        if let Some(failure) = &self.discovery_error
            && !self.discovery_retry_routes.is_empty()
        {
            choices.insert(
                0,
                ModelPickerChoice {
                    label: self
                        .status
                        .clone()
                        .unwrap_or_else(|| super::MODEL_DISCOVERY_FAILED.to_owned()),
                    target: Some(ModelChoiceTarget::RetryDiscovery(failure.clone())),
                    style: ModelPickerChoiceStyle::InlineRetry,
                    disabled: !self.can_retry_discovery(failure),
                    ..Default::default()
                },
            );
        }
        if self.discovery_retry_routes.is_empty()
            && (!self.discovery_denied_routes.is_empty()
                || !self.discovery_reopen_routes.is_empty())
            && let Some(status) = &self.status
        {
            let sign_in = self.settings.as_ref().and_then(|settings| {
                self.discovery_denied_routes
                    .iter()
                    .map(|(route, _)| route)
                    .chain(self.discovery_reopen_routes.iter())
                    .find_map(|route| {
                        settings.route_summaries.iter().find(|summary| {
                            &summary.id == route && summary.oauth_provider.is_some()
                        })
                    })
                    .map(|summary| {
                        summary
                            .credential_route
                            .clone()
                            .unwrap_or_else(|| summary.id.clone())
                    })
            });
            choices.insert(
                0,
                ModelPickerChoice {
                    label: status.clone(),
                    target: Some(
                        sign_in.map_or(ModelChoiceTarget::OpenSettings, ModelChoiceTarget::SignIn),
                    ),
                    style: ModelPickerChoiceStyle::InlineRetry,
                    ..Default::default()
                },
            );
        }
        if self.loading || self.saving || self.selection.is_none() {
            for choice in &mut choices {
                if matches!(
                    choice.target,
                    Some(ModelChoiceTarget::OpenSettings | ModelChoiceTarget::SignIn(_))
                ) {
                    continue;
                }
                if matches!(
                    choice.target,
                    Some(
                        ModelChoiceTarget::RefreshSelection | ModelChoiceTarget::RetryDiscovery(_)
                    )
                ) && !self.loading
                    && !self.saving
                {
                    continue;
                }
                choice.disabled = true;
            }
        }
        choices
    }

    pub fn menu_status(&self) -> Option<ModelMenuNotice> {
        self.menu_notice
            .clone()
            .or_else(|| {
                self.discovery_cancellation.as_ref().map(|_| {
                    if self.discovered_models.is_empty() {
                        ModelMenuNotice::Checking
                    } else {
                        ModelMenuNotice::Refreshing
                    }
                })
            })
            .or_else(|| {
                self.signed_out_model_with_alternative().map(|route| {
                    ModelMenuNotice::Text(format!(
                        "{} requires sign-in. Choose another configured model.",
                        crate::model_display::name(&route.model)
                    ))
                })
            })
            .or_else(|| {
                if (self.discovery_error.is_some() && !self.discovery_retry_routes.is_empty())
                    || !self.discovery_denied_routes.is_empty()
                    || !self.discovery_reopen_routes.is_empty()
                {
                    None
                } else {
                    self.status.clone().map(ModelMenuNotice::Text)
                }
            })
    }

    fn has_saved_routes(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| !settings.route_summaries.is_empty())
    }

    pub(super) fn selection_unavailable_notice(&self) -> ModelMenuNotice {
        if self.has_saved_routes() {
            ModelMenuNotice::SelectionUnavailableWithRoutes
        } else {
            ModelMenuNotice::SelectionUnavailableNoRoutes
        }
    }

    pub(super) fn sync_open_menu(&self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let menu = self.menu.borrow().clone();
        let choices = self.choices();
        let status = self.menu_status();
        if let Some(menu) = menu {
            menu.update(cx, |menu, cx| {
                menu.update_contents(choices, status, cx);
            });
        }
    }
}

pub(super) fn selection_notice(selection: &SeatModelSelectionView) -> Option<String> {
    if selection.selection.pending_failed {
        return Some(pending_failure_message(selection));
    }
    selection.selection.pending.as_ref()?;
    Some(format!(
        "Next: {}",
        selection
            .pending_route
            .as_ref()
            .map_or_else(|| "Model unavailable".to_owned(), route_label,)
    ))
}

pub fn pending_failure_message(selection: &SeatModelSelectionView) -> String {
    let label = pending_failure_label(selection).unwrap_or_else(|| "the pending model".to_owned());
    format!("Couldn’t apply {label}. Current selection shown.")
}

fn pending_failure_label(selection: &SeatModelSelectionView) -> Option<String> {
    let target = selection.selection.pending.as_ref()?;
    let settings = selection.route_settings.as_ref()?;
    let route_id = target.route_id.as_str();
    let summary = settings
        .route_summaries
        .iter()
        .find(|summary| summary.id.as_str() == route_id)?;
    let model = match &selection.pending_route {
        Some(SeatModelRouteStatus::Configured {
            route_id: resolved_route_id,
            model,
            ..
        }) if resolved_route_id.as_str() == route_id && !model.trim().is_empty() => model,
        _ if !summary.model.trim().is_empty() => &summary.model,
        _ => return None,
    };
    let duplicate = settings
        .route_summaries
        .iter()
        .filter(|route| route.model.as_str() == model.as_str())
        .count()
        > 1;
    let model = crate::model_display::name(model);
    let label = if duplicate {
        let route_label = choices::route_display_names(settings)
            .get(route_id)?
            .clone();
        format!("{model} · {route_label}")
    } else {
        model.to_owned()
    };
    (label.chars().count() <= 26).then_some(label)
}

fn route_label(route: &SeatModelRouteStatus) -> String {
    match route {
        SeatModelRouteStatus::Unavailable { .. } => "Model unavailable".to_owned(),
        SeatModelRouteStatus::Configured { model, .. } => crate::model_display::name(model),
    }
}

pub(super) fn unavailable_saved_model_label(
    target: &SeatModelRoute,
    settings: Option<&HostProviderRouteSettings>,
) -> Option<String> {
    let settings = settings?;
    let route_id = target.route_id.as_str();
    let route = settings
        .route_summaries
        .iter()
        .find(|summary| summary.id.as_str() == route_id)?;
    if route.model.trim().is_empty() {
        return None;
    }
    Some(crate::model_display::name(&route.model))
}
