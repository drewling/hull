use gpui::Context;
use hull_runtime::{SeatModelRouteStatus, SeatModelSelectionView};

use super::{MODEL_SELECTION_SAVED_FOR_NEXT_TURN, ModelPicker, choices, has_no_configured_model};
use crate::composer_pill::{ModelChipState, ModelChoiceTarget, ModelPickerChoice};

const PENDING_FAILED: &str = "Couldn’t apply the pending model. Current selection shown.";
const SEAT_HINT: &str = "Choose an available seat to select its model.";

impl ModelPicker {
    /// The seat's model could not be read once loading finished; the menu offers a retry.
    pub(super) fn unavailable(&self) -> bool {
        self.seat.is_some()
            && !self.loading
            && (self.selection.is_none() || self.settings.is_none())
    }

    pub fn chip_state(&self) -> ModelChipState {
        let no_model = has_no_configured_model(self.settings.as_ref());
        if self.saving || (self.loading && !no_model) {
            ModelChipState::Loading
        } else if no_model
            || self.unavailable()
            || self.signed_out_model_with_alternative().is_some()
            || self.selection.as_ref().is_some_and(|selection| {
                matches!(
                    selection.current_route,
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
        if self.unavailable() || self.signed_out_model_with_alternative().is_some() {
            return "Model unavailable".to_owned();
        }
        let Some(selection) = &self.selection else {
            return if !self.loading {
                "Model unknown"
            } else if has_no_configured_model(self.settings.as_ref()) {
                "No model"
            } else {
                "Loading model…"
            }
            .to_owned();
        };
        if selection.selection.current.is_none() && selection.selection.pending.is_none() {
            return super::NO_MODEL_SELECTED.to_owned();
        }
        route_label(&selection.current_route)
    }

    /// The line under the composer: saving, saved for next turn, the pending model or its failure.
    pub fn notice(&self) -> Option<String> {
        if self.saving {
            return Some("Saving model for the next turn…".to_owned());
        }
        if self.saved_notice_pending {
            return Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN.to_owned());
        }
        self.selection
            .as_ref()
            .and_then(selection_notice)
            .or_else(|| self.seat.is_none().then(|| SEAT_HINT.to_owned()))
    }

    pub fn choices(&self) -> Vec<ModelPickerChoice> {
        let busy = self.loading || self.saving;
        let mut rows = match (&self.settings, &self.selection) {
            (Some(settings), Some(_)) if !self.unavailable() => {
                choices::choices(settings, self.selection.as_ref(), &self.discovered_models)
            }
            _ => Vec::new(),
        };
        let connect_only =
            rows.len() == 1 && rows[0].target == Some(ModelChoiceTarget::OpenSettings);
        for row in &mut rows {
            row.disabled |= busy && row.is_model();
        }
        // One way to try again: after a failed load of the models or of the saved selection.
        if (self.discovery_problem.is_some() && self.discovery_cancellation.is_none())
            || self.unavailable()
        {
            rows.insert(
                0,
                ModelPickerChoice {
                    label: if self.unavailable() {
                        "Retry"
                    } else {
                        "Refresh models"
                    }
                    .to_owned(),
                    target: Some(ModelChoiceTarget::Refresh),
                    disabled: busy,
                    ..Default::default()
                },
            );
        }
        if !connect_only {
            rows.push(ModelPickerChoice {
                label: "Manage providers…".to_owned(),
                target: Some(ModelChoiceTarget::OpenSettings),
                ..Default::default()
            });
        }
        rows
    }

    /// The one line of status for an open model menu, and whether it is an error.
    pub fn menu_status(&self) -> Option<(String, bool)> {
        if self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.selection.pending_failed)
        {
            return Some((PENDING_FAILED.to_owned(), true));
        }
        if self.unavailable() {
            return Some(("Model selection unavailable".to_owned(), true));
        }
        if let Some(route) = self.signed_out_model_with_alternative() {
            return Some((
                format!(
                    "{} requires sign-in. Choose another configured model.",
                    crate::model_display::name(&route.model)
                ),
                false,
            ));
        }
        self.discovery_problem
            .clone()
            .map(|problem| (problem, true))
    }

    /// Pushes fresh rows and status into the open menu.
    pub(super) fn sync_open_menu(&self, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.borrow().clone().filter(|_| self.open) else {
            return;
        };
        let choices = self.choices();
        menu.update(cx, |menu, cx| menu.update_contents(choices, cx));
    }
}

pub(super) fn selection_notice(selection: &SeatModelSelectionView) -> Option<String> {
    if selection.selection.pending_failed {
        return Some(PENDING_FAILED.to_owned());
    }
    selection.selection.pending.as_ref()?;
    Some(format!(
        "Next: {}",
        selection
            .pending_route
            .as_ref()
            .map_or_else(|| "Model unavailable".to_owned(), route_label)
    ))
}

fn route_label(route: &SeatModelRouteStatus) -> String {
    match route {
        SeatModelRouteStatus::Unavailable { .. } => "Model unavailable".to_owned(),
        SeatModelRouteStatus::Configured { model, .. } => crate::model_display::name(model),
    }
}
