use crate::{
    Actor, AdvanceDecisionRouteInput, AnswerDecisionInput, ArtifactRef, AttemptId, CommandId,
    CreateDecisionInput, CreateWorkInput, ProjectId, RunId, TaskId,
};
use hull_core::{Message, QueueItemId, Scope, SeatId, SourceRevision};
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
    CreateWork {
        input: CreateWorkInput,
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
    CreateDecision(CreateDecisionInput),
    AdvanceDecisionRoute(AdvanceDecisionRouteInput),
    AnswerDecision(AnswerDecisionInput),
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
    Cancel {
        command_id: CommandId,
        run: RunId,
    },
}
