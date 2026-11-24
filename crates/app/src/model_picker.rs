//! Model selection for seat chat.
use gpui::{AppContext, Context, Entity, Task};
use hull_core::SeatId;
use hull_runtime::{
    HostProviderRouteSettings, SeatModelRouteStatus, SeatModelSelection, SeatModelSelectionView,
};

pub(crate) const LOADING_MODEL_STATUS: &str = "Checking providers…";
pub(crate) const MODEL_SELECTION_SAVED_FOR_NEXT_TURN: &str = "Saved for the next turn";
pub(crate) const MODEL_DISCOVERY_FAILED: &str =
    "Couldn’t load some models. Check provider settings.";
pub(crate) const MODEL_DISCOVERY_INCOMPLETE: &str = "Some models may be missing.";
pub(crate) const MODEL_DISCOVERY_TIMED_OUT: &str =
    "Model lookup timed out. Open the menu again to retry.";
use tokio_util::sync::CancellationToken;

use crate::composer_pill::{ModelChoiceTarget, ModelMenuNotice, ModelMenuState};
use crate::runtime_data::{ModelChangeError, RuntimeModelData};

mod choices;
pub(crate) use choices::REMOVED_MODEL_LABEL;
mod discovery;
mod menu;
pub(super) use menu::pending_failure_message;

fn has_no_configured_model(settings: Option<&HostProviderRouteSettings>) -> bool {
    settings.is_some_and(|settings| {
        !settings.provider_config_unavailable
            && settings.default_route.is_none()
            && settings.configured_routes.is_empty()
            && settings.route_summaries.is_empty()
    })
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "Menu visibility, I/O progress, deferred refresh, and saved-turn feedback are independent picker states."
)]
pub(crate) struct ModelPicker {
    data: RuntimeModelData,
    seat: Option<SeatId>,
    generation: u64,
    selection: Option<SeatModelSelectionView>,
    settings: Option<HostProviderRouteSettings>,
    discovered_models: Vec<(hull_runtime::RouteId, String)>,
    discovery_cancellation: Option<CancellationToken>,
    reload_task: Option<Task<()>>,
    pub open: bool,
    pub menu: ModelMenuState,
    loading: bool,
    saving: bool,
    include_catalog: bool,
    refresh_after_save: bool,
    saved_notice_pending: bool,
    pub status: Option<String>,
    menu_notice: Option<ModelMenuNotice>,
    unsettled_write: bool,
    confirmed_write: Option<SeatModelSelection>,
}

impl ModelPicker {
    pub fn new(data: RuntimeModelData) -> Self {
        Self {
            data,
            seat: None,
            generation: 0,
            selection: None,
            settings: None,
            discovered_models: Vec::new(),
            discovery_cancellation: None,
            reload_task: None,
            open: false,
            menu: std::rc::Rc::default(),
            loading: false,
            saving: false,
            include_catalog: false,
            refresh_after_save: false,
            saved_notice_pending: false,
            status: Some("Choose an available seat to select its model.".to_owned()),
            menu_notice: None,
            unsettled_write: false,
            confirmed_write: None,
        }
    }

    pub fn set_target(
        &mut self,
        data: RuntimeModelData,
        seat: Option<SeatId>,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() == data.project() && self.seat == seat && self.data.same_host(&data)
        {
            self.data = data;
            if self.unsettled_write {
                return;
            }
            if !self.loading
                && !self.saving
                && self.settings.as_ref().is_some_and(|settings| {
                    self.data
                        .model_route_settings()
                        .is_ok_and(|current| &current != settings)
                })
            {
                self.reload(cx);
            }
            return;
        }
        self.cancel_reload();
        self.generation = self.generation.wrapping_add(1);
        self.data = data;
        self.seat = seat;
        self.selection = None;
        self.settings = None;
        self.discovered_models.clear();
        self.open = false;
        self.saving = false;
        self.refresh_after_save = false;
        self.saved_notice_pending = false;
        self.menu_notice = None;
        self.unsettled_write = false;
        self.confirmed_write = None;
        self.reload(cx);
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if !open {
            self.cancel_discovery();
            if self.status.as_deref() == Some(LOADING_MODEL_STATUS) {
                self.status = None;
            }
            *self.menu.borrow_mut() = None;
        }
        if open && !self.saving && !self.unsettled_write {
            self.reload_selection(true, cx);
        }
        cx.notify();
    }

    pub fn set_include_catalog(&mut self, include: bool) {
        self.include_catalog = include;
    }

    pub(crate) fn refresh_after_change(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            self.refresh_after_save = true;
        } else if !self.unsettled_write {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_selection(false, cx);
    }

    pub fn select(&mut self, target: ModelChoiceTarget, cx: &mut Context<Self>) {
        if matches!(target, ModelChoiceTarget::RefreshSelection) {
            if !self.loading && !self.saving && !self.unsettled_write {
                self.reload_selection(false, cx);
            }
            return;
        }
        if self.loading
            || self.saving
            || self.unsettled_write
            || matches!(target, ModelChoiceTarget::OpenSettings)
        {
            return;
        }
        let (Some(seat), Some(selection)) = (self.seat, self.selection.as_ref()) else {
            return;
        };
        let revision = selection.selection.revision;
        self.saved_notice_pending = false;
        self.cancel_reload();
        let route_source = self
            .settings
            .as_ref()
            .and_then(|settings| settings.route_source.clone());
        let generation = self.generation;
        let data = self.data.clone();
        self.saving = true;
        *self.menu.borrow_mut() = None;
        self.open = false;
        self.menu_notice = None;
        self.status = Some("Saving model for the next turn…".to_owned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = save_model_choice(data, seat, revision, target, route_source).await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.saving = false;
                let refresh_after_save = std::mem::take(&mut this.refresh_after_save);
                *this.menu.borrow_mut() = None;
                this.apply_save_outcome(outcome, refresh_after_save, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_save_outcome(
        &mut self,
        outcome: SaveModelOutcome,
        refresh_after_save: bool,
        cx: &mut Context<Self>,
    ) {
        self.status = None;
        self.saved_notice_pending = false;
        self.unsettled_write = false;
        match outcome {
            SaveModelOutcome::Saved { returned, observed } => {
                self.apply_saved_outcome(returned, observed, refresh_after_save, cx);
            }
            SaveModelOutcome::ReturnedError { observed } => self.apply_returned_error(observed),
            SaveModelOutcome::NotStarted => {
                self.confirmed_write = None;
                self.selection = None;
                self.menu_notice = Some(self.selection_unavailable_notice());
            }
            SaveModelOutcome::OutcomeUnknown => {
                self.confirmed_write = None;
                self.selection = None;
                self.unsettled_write = true;
                self.menu_notice = Some(self.unknown_write_notice());
            }
        }
    }

    fn apply_saved_outcome(
        &mut self,
        returned: SeatModelSelection,
        observed: Result<SeatModelSelectionView, String>,
        refresh_after_save: bool,
        cx: &mut Context<Self>,
    ) {
        match observed {
            Ok(view) => {
                self.confirmed_write = None;
                self.settings = view.route_settings.clone();
                self.selection = Some(view.clone());
                self.menu_notice = view.selection.pending_failed.then(|| {
                    ModelMenuNotice::PendingModelFailed(Some(pending_failure_message(&view)))
                });
                if returned.pending.is_some()
                    && !returned.pending_failed
                    && !view.selection.pending_failed
                {
                    self.saved_notice_pending = true;
                    self.status = Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN.to_owned());
                }
            }
            Err(_) => {
                let next_turn = returned.pending.is_some() && !returned.pending_failed;
                self.confirmed_write = Some(returned);
                self.selection = None;
                self.menu_notice = Some(ModelMenuNotice::SavedDetailsUnavailable { next_turn });
                self.saved_notice_pending = next_turn;
                self.status = Some(if next_turn {
                    "Saved for the next turn · details unavailable".to_owned()
                } else {
                    "Model saved · details unavailable".to_owned()
                });
            }
        }
        if refresh_after_save {
            self.reload(cx);
        }
    }

    fn apply_returned_error(&mut self, observed: Result<SeatModelSelectionView, String>) {
        match observed {
            Ok(view) => {
                self.confirmed_write = None;
                self.settings = view.route_settings.clone();
                self.selection = Some(view.clone());
                self.menu_notice = Some(if view.selection.pending_failed {
                    ModelMenuNotice::PendingModelFailed(Some(pending_failure_message(&view)))
                } else {
                    ModelMenuNotice::ChangeUnconfirmedCurrent
                });
            }
            Err(_) => {
                self.confirmed_write = None;
                self.selection = None;
                self.menu_notice = Some(self.unknown_write_notice());
            }
        }
    }

    pub fn turn_started(&mut self, cx: &mut Context<Self>) {
        let saved_notice_pending = self.saved_notice_pending;
        self.saved_notice_pending = false;
        if self.status.as_deref() == Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN) {
            self.status = None;
            cx.notify();
        } else if saved_notice_pending {
            if matches!(
                self.menu_notice.as_ref(),
                Some(ModelMenuNotice::SavedDetailsUnavailable { next_turn: true })
            ) {
                self.menu_notice =
                    Some(ModelMenuNotice::SavedDetailsUnavailable { next_turn: false });
                self.status = Some("Model saved · details unavailable".to_owned());
            }
            cx.notify();
        }
    }

    pub fn submission_blocker(&self) -> Option<&'static str> {
        self.saving
            .then_some("Wait for the model selection to finish saving.")
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn has_no_configured_model(&self) -> bool {
        self.data
            .model_route_settings()
            .is_ok_and(|settings| has_no_configured_model(Some(&settings)))
    }

    pub fn selected_route_ready(&self) -> bool {
        let Some(view) = self.selection.as_ref() else {
            return false;
        };
        let pending = view.selection.pending.is_some() && !view.selection.pending_failed;
        let status = if pending {
            view.pending_route.as_ref().unwrap_or(&view.current_route)
        } else {
            &view.current_route
        };
        let SeatModelRouteStatus::Configured { route_id, .. } = status else {
            return false;
        };
        view.route_settings.as_ref().is_some_and(|settings| {
            !settings.provider_config_unavailable
                && settings.route_summaries.iter().any(|summary| {
                    &summary.id == route_id
                        && (summary.has_credential_metadata || summary.allows_keyless)
                })
        })
    }

    pub fn first_load_blocker(&self) -> Option<&'static str> {
        (self.loading && self.selection.is_none()).then_some("Waiting for the model to load.")
    }
}

enum SaveModelOutcome {
    Saved {
        returned: SeatModelSelection,
        observed: Result<SeatModelSelectionView, String>,
    },
    ReturnedError {
        observed: Result<SeatModelSelectionView, String>,
    },
    NotStarted,
    OutcomeUnknown,
}

async fn save_model_choice(
    data: RuntimeModelData,
    seat: SeatId,
    revision: u64,
    target: ModelChoiceTarget,
    route_source: Option<hull_core::SourceRevision>,
) -> SaveModelOutcome {
    let result = match target {
        ModelChoiceTarget::Configured(target) => {
            data.request_seat_model_change(seat, revision, target).await
        }
        ModelChoiceTarget::Catalog {
            source_route,
            model,
        } => match route_source {
            Some(route_source) => {
                data.request_catalog_model_change(hull_runtime::CatalogModelRequest {
                    project: data.project(),
                    seat,
                    expected_revision: revision,
                    source_route,
                    model,
                    route_source,
                })
                .await
            }
            None => return SaveModelOutcome::NotStarted,
        },
        ModelChoiceTarget::OpenSettings | ModelChoiceTarget::RefreshSelection => {
            return SaveModelOutcome::NotStarted;
        }
    };
    match result {
        Ok(returned) => SaveModelOutcome::Saved {
            returned,
            observed: data.seat_model_selection(seat).await,
        },
        Err(ModelChangeError::NotStarted) => SaveModelOutcome::NotStarted,
        Err(ModelChangeError::OutcomeUnknown) => SaveModelOutcome::OutcomeUnknown,
        Err(ModelChangeError::RuntimeReturnedError) => SaveModelOutcome::ReturnedError {
            observed: data.seat_model_selection(seat).await,
        },
    }
}

impl Drop for ModelPicker {
    fn drop(&mut self) {
        self.cancel_reload();
    }
}

pub(crate) fn create(data: RuntimeModelData, cx: &mut gpui::App) -> Entity<ModelPicker> {
    cx.new(|_| ModelPicker::new(data))
}

#[cfg(test)]
mod tests;
