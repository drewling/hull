use crate::{
    Actor, AdvanceDecisionRouteInput, AnswerDecisionInput, ArtifactRef, AttemptId,
    CancelDecisionInput, CommandId, CreateDecisionInput, CreateMissionInput, CreatePodInput,
    CreateSliceInput, CreateWorkInput, ProjectId, RenamePodInput, RenameSeatInput, RunId,
    SetSeatPodInput, TaskId,
};
use hull_core::{Message, QueueItemId, Scope, SeatId, SourceRevision, WorkHandoffContext};
use hull_providers::{ProviderEffort, RouteId};
use std::path::PathBuf;

/// Commands implemented by the Runtime facade.
pub enum RuntimeCommand {
    CreateProject {
        command_id: CommandId,
        project: ProjectId,
        name: String,
        root: Option<PathBuf>,
    },
    RenameProject {
        command_id: CommandId,
        project: ProjectId,
        name: String,
    },
    ArchiveProject {
        command_id: CommandId,
        project: ProjectId,
        archived: bool,
    },
    ReorderProject {
        command_id: CommandId,
        project: ProjectId,
        before: Option<ProjectId>,
    },
    CreateSeat {
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: String,
        role: String,
    },
    CreateSeatWithPurpose {
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: String,
        role: String,
        purpose: String,
    },
    CreatePod(CreatePodInput),
    RenamePod(RenamePodInput),
    RenameSeat(RenameSeatInput),
    SetSeatPod(SetSeatPodInput),
    CreateTask {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: String,
        queue_item: QueueItemId,
        owner: SeatId,
    },
    CreateTaskWithInput {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: String,
        queue_item: Option<QueueItemId>,
        owner: SeatId,
        input: ArtifactRef,
    },
    SetWorkExecutionInput {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        input: ArtifactRef,
    },
    CreateMission {
        input: CreateMissionInput,
    },
    CreateSlice {
        input: CreateSliceInput,
    },
    CreateWork {
        input: CreateWorkInput,
    },
    HandoffWork {
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        seat: SeatId,
        context: WorkHandoffContext,
    },
    SetObligationBlocked {
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_queue_version: u64,
        seat: SeatId,
        reason: Option<String>,
    },
    AttachWorkEvidence {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        seat: SeatId,
        artifact: ArtifactRef,
    },
    CompleteWorkWithEvidence {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        seat: SeatId,
        evidence: Vec<ArtifactRef>,
    },
    AcceptWork {
        command_id: CommandId,
        task: TaskId,
        actor: Actor,
        expected_work_revision: u64,
        evidence: Vec<ArtifactRef>,
    },
    CreateDecision(CreateDecisionInput),
    AdvanceDecisionRoute(AdvanceDecisionRouteInput),
    AnswerDecision(AnswerDecisionInput),
    CancelDecision(CancelDecisionInput),
    Generate {
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    },
    /// Generates once over an explicitly ordered, bounded route set.
    /// Each `(attempt, route)` pair is persisted as a distinct immutable attempt.
    GenerateRoutes {
        command_id: CommandId,
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        routes: Vec<(AttemptId, RouteId)>,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    },
    /// Explicitly retries an interrupted run with a caller-supplied fresh attempt ID.
    /// The route, task, scope, and owner are recovered from the immutable persisted run history.
    RetryInterrupted {
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    },
    Cancel {
        command_id: CommandId,
        run: RunId,
    },
}
