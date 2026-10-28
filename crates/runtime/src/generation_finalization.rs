use crate::{ActiveRun, Runtime, RuntimeError};
use hull_core::{AttemptId, AttemptState, CommandId, OwnerFence, RunId, RunState};
use hull_store::ProjectOperationRef;

pub(super) struct TerminalStateInput {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) fence: OwnerFence,
    pub(super) operation: ProjectOperationRef,
    pub(super) transition: TerminalTransition,
}

pub(super) enum TerminalTransition {
    CancellationAlreadyCommitted,
    FallbackSettled(RunState),
    AttemptAndRun {
        attempt: AttemptState,
        run: RunState,
    },
}

pub(super) async fn persist_terminal_state(
    runtime: &Runtime,
    input: TerminalStateInput,
    active_run: &ActiveRun,
) -> Option<RuntimeError> {
    let result = match input.transition {
        TerminalTransition::CancellationAlreadyCommitted => return None,
        TerminalTransition::FallbackSettled(state) => {
            runtime
                .store_call(move |store| {
                    store.transition_run(
                        CommandId::new(),
                        input.run,
                        state,
                        input.fence,
                        &input.operation,
                    )
                })
                .await
        }
        TerminalTransition::AttemptAndRun { attempt, run } => {
            if let Err(error) = runtime
                .store_call({
                    let operation = input.operation.clone();
                    move |store| {
                        store.transition_attempt(
                            CommandId::new(),
                            input.run,
                            input.attempt,
                            attempt,
                            input.fence,
                            &operation,
                        )
                    }
                })
                .await
            {
                return Some(error);
            }
            runtime
                .store_call(move |store| {
                    store.transition_run(
                        CommandId::new(),
                        input.run,
                        run,
                        input.fence,
                        &input.operation,
                    )
                })
                .await
        }
    };

    result
        .map(|_| {
            active_run
                .terminal_persisted
                .store(true, std::sync::atomic::Ordering::Release);
        })
        .err()
}
