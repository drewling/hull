use crate::{RouteRegistry, RuntimeError, ToolDispatchMode};
use hull_core::{Message, ProjectId, RunId, RunTarget, Scope, SeatId, TaskId};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{SeatModelAdmission, WakeGenerateAdmission};
use tokio::sync::oneshot;

use crate::RunAdmitted;

pub(super) struct GenerateInnerInput {
    pub(super) run: RunId,
    /// None for the Hull lead, which runs with no project and no task.
    pub(super) work: Option<(Scope, TaskId)>,
    pub(super) owner: SeatId,
    /// A supplied or resolved route; absent before saved-selection resolution without a fallback.
    pub(super) route_id: Option<RouteId>,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) wake_admission: Option<WakeGenerateAdmission>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) route_registry: Option<RouteRegistry>,
    pub(super) use_seat_model_selection: bool,
    pub(super) seat_model_admission: Option<SeatModelAdmission>,
    pub(super) persist_user_turn: bool,
    pub(super) pending_message: Option<hull_store::PendingMessage>,
    pub(super) admission_receipt: Option<oneshot::Sender<RunAdmitted>>,
    pub(super) submission_receipt: Option<oneshot::Sender<Result<(), RuntimeError>>>,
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
    if input.tool_dispatch == ToolDispatchMode::Disabled && input.wake_admission.is_some() {
        return Err(RuntimeError::InvalidRouteSet);
    }
    Ok(())
}
