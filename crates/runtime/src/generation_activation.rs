use crate::{
    ActiveRun, ActiveRunGuard, DEFAULT_SEAT_SYSTEM_PROMPT, ProviderRegistration, Route,
    RunAdmitted, RunDone, Runtime, RuntimeError, ToolDispatchMode, UserModelRewriteDispatchPin,
    generation_admission::PreparedGenerationAdmission, generation_payload::GenerateInnerInput,
    generation_setup::PreparedGenerationRoutes,
};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunContext, RunId, Scope, SeatId,
};
use hull_providers::ProviderEffort;
use hull_store::{CommitReceipt, GenerateAdmission};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct GenerationActivation {
    pub(super) _tool_activity: crate::tool_activity::ToolActivityRunGuard,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) scope: Option<Scope>,
    pub(super) owner: SeatId,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) retry_interrupted: bool,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) rewrite_pin: Option<UserModelRewriteDispatchPin>,
    pub(super) has_tools: bool,
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) admission_receipt: CommitReceipt,
    pub(super) context: RunContext,
    pub(super) transcript_history: Vec<Message>,
    pub(super) prior_chat_history: Vec<Message>,
    pub(super) prior_transcript_sequence: u64,
    pub(super) default_system_message: Message,
    pub(super) default_system_is_persisted: bool,
    pub(super) cancellation: CancellationToken,
    pub(super) _active_guard: ActiveRunGuard,
}

#[allow(clippy::too_many_lines)] // Keep durable admission, event publication, and active-run handoff ordered.
pub(super) async fn activate_prepared(
    runtime: &Runtime,
    prepared: PreparedGenerationAdmission,
) -> Result<Box<GenerationActivation>, RuntimeError> {
    let PreparedGenerationAdmission {
        input,
        routes: prepared_routes,
        admission,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
    } = prepared;
    let GenerateInnerInput {
        run,
        work,
        owner,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        decision_retry,
        tool_dispatch,
        rewrite_pin,
        ..
    } = input;
    let scope = work.map(|(scope, _)| scope);
    let task = work.map(|(_, task)| task);
    let PreparedGenerationRoutes {
        route,
        has_tools,
        provider,
        ..
    } = prepared_routes;
    let GenerateAdmission {
        receipt: admission_receipt,
        context,
    } = admission;

    let (default_system_message, default_system_is_persisted) = default_system_message(
        &transcript_history,
        if scope.is_some() {
            DEFAULT_SEAT_SYSTEM_PROMPT
        } else {
            crate::tools::host::HULL_LEAD_PROMPT
        },
    );
    let attempt = if retry_interrupted {
        let (route_id, model) = (route.id.as_str().to_owned(), route.model.clone());
        match runtime
            .store_call(move |store| {
                store.next_attempt(run, &route_id, &model, decision_retry.as_ref())
            })
            .await
        {
            Ok(attempt) => attempt,
            Err(error) => {
                if let Err(cleanup_error) = runtime
                    .cleanup_failed_attempt_admission(
                        scope.as_ref().map(Scope::project),
                        run,
                        owner,
                    )
                    .await
                {
                    tracing::warn!(%cleanup_error, "Failed to clean up rejected attempt admission");
                }
                return Err(error);
            }
        }
    } else {
        AttemptId::FIRST
    };
    runtime.inner.tool_activity.set_attempt(run, attempt);
    let tool_activity = runtime.inner.tool_activity.finish_guard(run);
    let active =
        register_active_run_or_cleanup(runtime, run, owner, scope.as_ref().map(Scope::project))
            .await?;
    // Admission observers are optional and may have disconnected.
    drop(runtime.inner.admitted.send(RunAdmitted {
        project: scope.as_ref().map(Scope::project),
        task,
        run,
        attempt,
        owner,
    }));

    Ok(Box::new(GenerationActivation {
        _tool_activity: tool_activity,
        run,
        attempt,
        scope,
        owner,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        tool_dispatch,
        rewrite_pin,
        has_tools,
        route,
        provider,
        admission_receipt,
        context,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
        default_system_message,
        default_system_is_persisted,
        cancellation: active.cancellation,
        _active_guard: active.active_guard,
    }))
}

async fn register_active_run_or_cleanup(
    runtime: &Runtime,
    run: RunId,
    owner: SeatId,
    project: Option<ProjectId>,
) -> Result<ActiveRunRegistration, RuntimeError> {
    match register_active_run(runtime, run, owner, project) {
        Ok(active) => Ok(active),
        Err(RuntimeError::ShuttingDown) => {
            runtime
                .cleanup_failed_attempt_admission(project, run, owner)
                .await?;
            Err(RuntimeError::ShuttingDown)
        }
        Err(error) => Err(error),
    }
}

fn default_system_message(transcript_history: &[Message], prompt: &str) -> (Message, bool) {
    let message = transcript_history
        .iter()
        .find(|message| is_single_text_system_message(message, prompt))
        .cloned()
        .unwrap_or_else(|| {
            Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: prompt.to_owned(),
                }],
            )
        });
    let persisted = transcript_history
        .iter()
        .any(|candidate| candidate.id() == message.id());
    (message, persisted)
}

/// Returns whether a message is Runtime's built-in seat system prompt.
#[must_use]
pub fn is_default_seat_system_message(message: &Message) -> bool {
    is_single_text_system_message(message, DEFAULT_SEAT_SYSTEM_PROMPT)
        || is_single_text_system_message(message, crate::tools::host::HULL_LEAD_PROMPT)
}

fn is_single_text_system_message(message: &Message, expected_text: &str) -> bool {
    message.role() == Role::System
        && matches!(message.content(), [ContentBlock::Text { text }] if text == expected_text)
}

pub(super) fn transcript_without_builtin_prompt(transcript_history: &[Message]) -> Vec<Message> {
    transcript_history
        .iter()
        .filter(|message| !is_default_seat_system_message(message))
        .filter(|message| !crate::prompt_context::is_instruction_warning(message))
        .cloned()
        .collect()
}

struct ActiveRunRegistration {
    cancellation: CancellationToken,
    active_guard: ActiveRunGuard,
}

fn register_active_run(
    runtime: &Runtime,
    run: RunId,
    owner: SeatId,
    project: Option<ProjectId>,
) -> Result<ActiveRunRegistration, RuntimeError> {
    let cancellation = CancellationToken::new();
    let done = Arc::new(RunDone {
        finished: std::sync::atomic::AtomicBool::new(false),
        cancellation_persisted: std::sync::atomic::AtomicBool::new(false),
        changed: tokio::sync::Notify::new(),
    });
    let active_run = ActiveRun {
        cancellation: cancellation.clone(),
        owner,
        project,
        done: done.clone(),
    };
    {
        let mut active = runtime
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if active.contains_key(&run) {
            return Err(RuntimeError::RunNotActive);
        }
        if runtime
            .inner
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(RuntimeError::ShuttingDown);
        }
        active.insert(run, active_run);
    }
    runtime.inner.changed.notify_waiters();
    let active_guard = ActiveRunGuard {
        inner: runtime.inner.clone(),
        run,
        done,
        project,
        owner,
    };
    Ok(ActiveRunRegistration {
        cancellation,
        active_guard,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        default_system_message, is_default_seat_system_message, register_active_run,
        register_active_run_or_cleanup, transcript_without_builtin_prompt,
    };
    use crate::CommandId;
    use crate::{DEFAULT_SEAT_SYSTEM_PROMPT, Runtime, RuntimeError, ShutdownMode};
    use hull_core::{
        ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, RunTarget, SeatId,
    };
    use std::future::Future;

    #[test]
    fn builtin_prompt_filter_preserves_mixed_system_and_user_messages() {
        let mixed_system = Message::new(
            MessageId::new(),
            Role::System,
            vec![
                ContentBlock::Text {
                    text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
                },
                ContentBlock::Text {
                    text: "Keep this separate system context".to_owned(),
                },
            ],
        );
        let mixed_user = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
            }],
        );

        let warning = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "Hull instruction warning: project instructions (AGENTS.md) was truncated."
                    .into(),
            }],
        );
        let history = [mixed_system.clone(), mixed_user.clone(), warning];
        let (current, persisted) = default_system_message(&history, DEFAULT_SEAT_SYSTEM_PROMPT);
        let projected = transcript_without_builtin_prompt(&history);

        assert!(!persisted);
        assert_ne!(current.id(), mixed_system.id());
        assert_eq!(projected.len(), 2);
        assert_eq!(projected[0].id(), mixed_system.id());
        assert_eq!(projected[1].id(), mixed_user.id());
        assert!(!is_default_seat_system_message(&mixed_system));
        assert!(!is_default_seat_system_message(&mixed_user));
    }

    #[tokio::test]
    async fn shutdown_rejects_late_active_run_registration() {
        let directory = tempfile::tempdir().unwrap();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        let runtime = Runtime::new(
            store,
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();

        runtime.shutdown(ShutdownMode::Drain).await.unwrap();

        assert!(matches!(
            register_active_run(
                &runtime,
                RunId::new(),
                SeatId::new(),
                Some(ProjectId::new())
            ),
            Err(RuntimeError::ShuttingDown)
        ));
    }

    #[tokio::test]
    async fn shutdown_between_host_admission_and_registration_fails_the_durable_run() {
        let directory = tempfile::tempdir().unwrap();
        let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
        let runtime = Runtime::new(
            store,
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let run = RunId::new();
        let owner = SeatId::HULL_LEAD;
        runtime
            .store_call(move |store| {
                store.admit_generate(
                    CommandId::new(),
                    &hull_store::NewRun {
                        id: run,
                        target: RunTarget::Host,
                        seat: owner,
                        route_id: "route".to_owned(),
                        model: "model".to_owned(),
                    },
                    &[],
                    hull_store::GenerateAdmissionOptions::default(),
                )
            })
            .await
            .unwrap();

        let (release_shutdown, wait_to_release_shutdown) = tokio::sync::oneshot::channel();
        *runtime.inner.routine_scheduler_task.lock().unwrap() = Some(tokio::spawn(async move {
            assert!(wait_to_release_shutdown.await.is_ok());
        }));
        let shutdown_runtime = runtime.clone();
        let (shutdown_pending, shutdown_pending_receiver) = tokio::sync::oneshot::channel();
        let shutdown = tokio::spawn(async move {
            let shutdown = shutdown_runtime.shutdown(ShutdownMode::Drain);
            tokio::pin!(shutdown);
            let mut shutdown_pending = Some(shutdown_pending);
            std::future::poll_fn(|context| {
                let result = shutdown.as_mut().poll(context);
                if result.is_pending()
                    && let Some(shutdown_pending) = shutdown_pending.take()
                {
                    assert!(shutdown_pending.send(()).is_ok());
                }
                result
            })
            .await
        });
        shutdown_pending_receiver.await.unwrap();
        assert!(
            runtime
                .inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(matches!(
            register_active_run_or_cleanup(&runtime, run, owner, None).await,
            Err(RuntimeError::ShuttingDown)
        ));
        let record = runtime
            .store_call(move |store| store.run_record(None, run))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.state, RunState::Failed);
        release_shutdown.send(()).unwrap();
        shutdown.await.unwrap().unwrap();
    }
}
