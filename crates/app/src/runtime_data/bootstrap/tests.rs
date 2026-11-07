use self::fixtures::ComposerStartFixture;
use super::{
    MAX_ACTIVE_READS, ProjectListLoadOutcome, ProjectLoadError, ProjectLoadOutcome,
    ProjectSelection, ProjectSelectionEpoch, ReadAdmission, ReadTracker, RuntimeHost,
    expand_registered_prompt_command, is_prompt_command, message_blocks, routine_target_guidance,
};
use hull_core::{
    CommandId, ContentBlock, DeliveryPolicy, EventCursor, LearningControls, ModelScope,
    ModelStateRevision, ProjectId, RunId, RunState, Scope, SeatId, TaskId, Timestamp, UserModelId,
    ViewAvailability,
};
use hull_runtime::{CreateWorkInput, ManualAnswerLearningStatus, RuntimeCommand, ShutdownMode};
use std::{
    fs,
    future::Future,
    sync::Arc,
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[path = "fixtures.rs"]
mod fixtures;
#[path = "model_selection_tests.rs"]
mod model_selection_tests;

pub(crate) use self::fixtures::block_on_without_tokio;

#[path = "tests/project_and_host.rs"]
mod project_and_host;
#[path = "tests/project_events.rs"]
mod project_events;
#[path = "tests/read_admission.rs"]
mod read_admission;
#[path = "tests/seat_messages.rs"]
mod seat_messages;
#[path = "tests/work_start.rs"]
mod work_start;
