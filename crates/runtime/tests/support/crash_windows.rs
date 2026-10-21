use hull_core::{AttemptId, EffectId, RunId, TaskId};

/// Durable boundaries at which a restart acceptance test may terminate its owned child.
/// This classifies checkpoints only. It does not simulate or prove recovery behavior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CrashWindow {
    BeforeEffectIntent,
    AfterIntentBeforeDispatch,
    AfterDispatchBeforeReceipt,
    AfterReceipt,
}

impl CrashWindow {
    pub const ALL: [Self; 4] = [
        Self::BeforeEffectIntent,
        Self::AfterIntentBeforeDispatch,
        Self::AfterDispatchBeforeReceipt,
        Self::AfterReceipt,
    ];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::BeforeEffectIntent => "hull-checkpoint:before-effect-intent",
            Self::AfterIntentBeforeDispatch => "hull-checkpoint:after-intent-before-dispatch",
            Self::AfterDispatchBeforeReceipt => "hull-checkpoint:after-dispatch-before-receipt",
            Self::AfterReceipt => "hull-checkpoint:after-receipt",
        }
    }
}

/// Identifies the production-owned work represented by a crash checkpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrashCheckpoint {
    pub window: CrashWindow,
    pub task_id: TaskId,
    pub run_id: RunId,
    pub attempt_id: AttemptId,
    pub effect_id: EffectId,
}

impl CrashCheckpoint {
    /// Formats a deterministic checkpoint line for the existing child-output barrier.
    pub fn marker(&self) -> String {
        format!(
            "{} task={} run={} attempt={} effect={}",
            self.window.marker(),
            self.task_id,
            self.run_id,
            self.attempt_id,
            self.effect_id
        )
    }
}
