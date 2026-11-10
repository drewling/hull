use crate::{RouteRegistry, RuntimeError, ToolDispatchMode, UserModelRewriteDispatchPin};
use hull_core::{Message, ProjectId, RunId, RunTarget, Scope, SeatId, SourceRevision, TaskId};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{SeatModelAdmission, WakeGenerateAdmission};

pub(super) struct GenerateInnerInput {
    pub(super) command_id: hull_core::CommandId,
    pub(super) run: RunId,
    /// None for the Hull lead, which runs with no project and no task.
    pub(super) work: Option<(Scope, TaskId)>,
    pub(super) owner: SeatId,
    pub(super) route_id: RouteId,
    pub(super) route_source: SourceRevision,
    pub(super) messages: Vec<Message>,
    pub(super) portable_instruction_source: Option<SourceRevision>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) retry_interrupted: bool,
    pub(super) decision_retry: Option<hull_store::InterruptedRunDecisionLink>,
    pub(super) route_plan: Option<Vec<RouteId>>,
    pub(super) wake_admission: Option<WakeGenerateAdmission>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) rewrite_pin: Option<UserModelRewriteDispatchPin>,
    pub(super) route_registry: Option<RouteRegistry>,
    pub(super) use_seat_model_selection: bool,
    pub(super) seat_model_admission: Option<SeatModelAdmission>,
    pub(super) persist_user_turn: bool,
}

impl GenerateInnerInput {
    pub(super) fn project(&self) -> Option<ProjectId> {
        self.work.map(|(scope, _)| scope.project())
    }

    pub(super) fn target(&self) -> RunTarget {
        match self.work {
            Some((scope, task)) => RunTarget::Project {
                project: scope.project(),
                task,
            },
            None => RunTarget::Host,
        }
    }
}

pub(super) fn validate(input: &GenerateInnerInput) -> Result<(), RuntimeError> {
    if let Some(pin) = input.decision_retry.as_ref()
        && (!input.retry_interrupted
            || pin.run != input.run
            || input.route_plan.is_some()
            || input.wake_admission.is_some()
            || input.use_seat_model_selection)
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    if input.tool_dispatch == ToolDispatchMode::Disabled
        && (input.wake_admission.is_some() || input.route_plan.is_some())
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    if input.use_seat_model_selection && (input.retry_interrupted || input.route_plan.is_some()) {
        return Err(RuntimeError::InvalidRouteSet);
    }
    Ok(())
}
