use self::fixtures::ComposerStartFixture;
use super::{
    MAX_ACTIVE_READS, ProjectLoadError, ProjectSelection, ReadAdmission,
    expand_registered_prompt_command, is_prompt_command, message_blocks, routine_target_guidance,
};
use hull_core::CreateWorkInput;
use hull_core::{
    CommandId, ContentBlock, EventCursor, LearningControls, ModelScope, ModelStateRevision,
    ProjectId, RunId, RunState, Scope, SeatId, TaskId, UserModelId,
};
use hull_runtime::{ManualAnswerLearningStatus, ShutdownMode};
use std::{
    fs,
    future::Future,
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};
use uuid::Uuid;

mod fixtures;
mod model_selection_tests;

pub(crate) use self::fixtures::block_on_without_tokio;

mod project_and_host;
mod project_events;
mod read_admission;
mod seat_messages;
mod seat_tool_dispatch;
mod work_start;
