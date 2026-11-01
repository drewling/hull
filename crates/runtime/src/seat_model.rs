use crate::{RouteRegistry, Runtime, RuntimeError};
use hull_core::{
    CommandId, ProjectId, SeatId, SeatModelRoute, SeatModelSelection, SeatModelTarget,
};
use hull_providers::RouteId;
use hull_store::{ProjectOperationRef, SeatModelSelectionReceipt};

/// Route facts for a saved seat selection. `Configured` describes Runtime configuration only,
/// not credentials, authentication, provider availability, or request success.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatModelRouteStatus {
    Configured {
        route_id: RouteId,
        provider_id: String,
        provider_name: String,
        model: String,
    },
    Unavailable {
        reason: SeatModelUnavailableReason,
    },
}

/// Why a saved selection cannot be resolved from the Runtime's current host route snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeatModelUnavailableReason {
    HostRouteSettingsUnavailable,
    NoHostDefault,
    RouteRemoved,
    RouteSourceChanged,
    ProviderRegistrationMissing,
}

/// Saved intent paired with its current configuration-only interpretation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatModelSelectionView {
    pub selection: SeatModelSelection,
    pub current_route: SeatModelRouteStatus,
    pub pending_route: Option<SeatModelRouteStatus>,
}

impl Runtime {
    pub(crate) async fn fail_unavailable_pending_selection(
        &self,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        target: &SeatModelTarget,
        operation: Option<&crate::project_operation::ProjectOperationOwner>,
    ) -> Result<bool, RuntimeError> {
        let command_id = CommandId::new();
        let target = target.clone();
        if let Some(operation) = operation {
            let operation = operation.reference();
            return self
                .store_call(move |store| {
                    store.fail_pending_seat_model_change(
                        command_id,
                        project,
                        seat,
                        expected_revision,
                        &target,
                        &operation,
                    )
                })
                .await
                .map(|receipt| receipt.is_some());
        }

        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| {
                store.fail_pending_seat_model_change(
                    command_id,
                    project,
                    seat,
                    expected_revision,
                    &target,
                    &operation_ref,
                )
            })
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(receipt), Ok(())) => Ok(receipt.is_some()),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Reads durable seat route intent and resolves it against one current host-registry snapshot.
    /// The returned configuration status is not an authentication or connectivity check.
    ///
    /// # Errors
    /// Returns an error if Store access fails, the seat does not exist, or Runtime is shutting down.
    pub async fn seat_model_selection(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<SeatModelSelectionView, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let selection = self
            .store_call(move |store| store.seat_model_selection(project, seat))
            .await?;
        let registry = self.route_registry_snapshot()?;
        let current_route = resolve_target_status(&registry, &selection.current);
        let pending_route = selection
            .pending
            .as_ref()
            .map(|target| resolve_target_status(&registry, target));
        Ok(SeatModelSelectionView {
            selection,
            current_route,
            pending_route,
        })
    }

    /// Saves a configured route or a reset to the host default using last-request-wins semantics.
    /// Explicit route targets must still match the current host configuration revision.
    ///
    /// # Errors
    /// Returns an error if authorization fails, the expected revision is stale, the target is
    /// invalid, or persistence fails.
    pub async fn request_seat_model_change(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
    ) -> Result<SeatModelSelectionReceipt, RuntimeError> {
        let _public_operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let operation_ref: ProjectOperationRef = operation.reference();
        let replay = self
            .store_call({
                let target = target.clone();
                let operation_ref = operation_ref.clone();
                move |store| {
                    store.replay_seat_model_change(
                        command_id,
                        project,
                        seat,
                        expected_revision,
                        &target,
                        &operation_ref,
                    )
                }
            })
            .await?;
        if let Some(replay) = replay {
            operation.complete_without_generation(self).await?;
            return Ok(replay);
        }
        if matches!(target, SeatModelTarget::Explicit(_)) {
            let registry = self.route_registry_snapshot()?;
            resolve_target_route(&registry, &target)?;
        }
        let result = self
            .store_call({
                let target = target.clone();
                move |store| {
                    store.request_seat_model_change(
                        command_id,
                        project,
                        seat,
                        expected_revision,
                        target,
                        &operation_ref,
                    )
                }
            })
            .await;
        match result {
            Ok(receipt) => {
                operation.complete_without_generation(self).await?;
                Ok(receipt)
            }
            Err(error) => {
                operation.complete_without_generation(self).await?;
                Err(error)
            }
        }
    }
}

pub(crate) fn admission_target(selection: &SeatModelSelection) -> (&SeatModelTarget, bool) {
    let apply_pending = selection.pending.is_some()
        && selection.outcome != Some(hull_core::SeatModelSelectionOutcome::Failed);
    let target = if apply_pending {
        selection.pending.as_ref().unwrap_or(&selection.current)
    } else {
        &selection.current
    };
    (target, apply_pending)
}

pub(crate) fn resolve_target_route(
    registry: &RouteRegistry,
    target: &SeatModelTarget,
) -> Result<SeatModelRoute, RuntimeError> {
    let settings = registry
        .host_settings
        .as_ref()
        .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
    let source_revision = settings
        .route_source
        .as_ref()
        .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
    let route_id = match target {
        SeatModelTarget::HostDefault => settings
            .default_route
            .as_ref()
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?,
        SeatModelTarget::Explicit(route) => {
            if &route.source_revision != source_revision {
                return Err(RuntimeError::SeatModelRouteUnavailable);
            }
            let Some(configured_route) =
                registry.routes.get(&RouteId::from(route.route_id.as_str()))
            else {
                return Err(RuntimeError::SeatModelRouteUnavailable);
            };
            if !registry.providers.contains_key(&configured_route.provider) {
                return Err(RuntimeError::SeatModelRouteUnavailable);
            }
            return Ok(route.clone());
        }
    };
    let Some(configured_route) = registry.routes.get(route_id) else {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    };
    if !registry.providers.contains_key(&configured_route.provider) {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    }
    Ok(SeatModelRoute {
        route_id: route_id.as_str().to_owned(),
        source_revision: source_revision.clone(),
    })
}

pub(crate) fn resolve_target_status(
    registry: &RouteRegistry,
    target: &SeatModelTarget,
) -> SeatModelRouteStatus {
    let Some(settings) = registry.host_settings.as_ref() else {
        return unavailable(SeatModelUnavailableReason::HostRouteSettingsUnavailable);
    };
    let Some(source_revision) = settings.route_source.as_ref() else {
        return unavailable(SeatModelUnavailableReason::HostRouteSettingsUnavailable);
    };
    let route_id = match target {
        SeatModelTarget::HostDefault => match settings.default_route.as_ref() {
            Some(route) => route.clone(),
            None => return unavailable(SeatModelUnavailableReason::NoHostDefault),
        },
        SeatModelTarget::Explicit(route) => {
            if &route.source_revision != source_revision {
                return unavailable(SeatModelUnavailableReason::RouteSourceChanged);
            }
            RouteId::from(route.route_id.as_str())
        }
    };
    let Some(route) = registry.routes.get(&route_id) else {
        return unavailable(SeatModelUnavailableReason::RouteRemoved);
    };
    let Some(provider) = registry.providers.get(&route.provider) else {
        return unavailable(SeatModelUnavailableReason::ProviderRegistrationMissing);
    };
    SeatModelRouteStatus::Configured {
        route_id,
        provider_id: route.provider.as_str().to_owned(),
        provider_name: provider.name.clone(),
        model: route.model.clone(),
    }
}

fn unavailable(reason: SeatModelUnavailableReason) -> SeatModelRouteStatus {
    SeatModelRouteStatus::Unavailable { reason }
}
