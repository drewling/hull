use super::{
    DueWakePage, DueWakeProjectPage, ProjectId, ProviderEffort, RouteId, RunId, Runtime,
    RuntimeError, StoreError, Timestamp, WakeFailure, WakeId, WakeIntent, WakeState,
    WakeStopReason, wake_scan::decide_wake_retry, workflows,
};
use crate::runtime_error::RuntimeStoreFailure;
use crate::tools::messaging::FinalAnswer;
use hull_core::TaskState;
use hull_core::{
    COMMAND_FINISHED, COMMAND_SENDER, ContentBlock, DecisionResponsePayload, DecisionValue,
    Message, MessageId, Role,
};
use tokio_util::task::task_tracker::TaskTrackerToken;

const ANSWERED: &str =
    "your earlier question for this task. Use this structured response to continue the same work:";
const CANCELLED_QUESTION: &str = "The following user message records a cancelled ask-user decision. It is not an answer. No answer was supplied, so do not infer one. Reassess whether the task can safely continue; otherwise ask a new question or report what remains blocked. Follow the original task and higher-priority instructions.";

fn answer_context_message(context: &str, data: Option<&serde_json::Value>) -> Message {
    let away = data.is_some_and(|value| value["source"] == "away");
    let source = if away {
        "Hull in Away mode answered"
    } else {
        "The user answered"
    };
    let mut message = Message::from_text(Role::User, format!("{source} {ANSWERED}\n{context}"));
    if let Some(display) = data.and_then(inbox_answer_display) {
        message = message.with_display_text(display);
    }
    if away {
        message = message.with_sender_label("Hull, while you were away".to_owned());
    }
    message
}

fn inbox_answer_display(context: &serde_json::Value) -> Option<String> {
    let response =
        serde_json::from_value::<DecisionResponsePayload>(context.get("response")?.clone()).ok()?;
    let selected = context
        .get("selected_option")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Answer");
    let answer = match response {
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(value),
        } => value,
        DecisionResponsePayload::ResolveBlock { answer } => answer,
        DecisionResponsePayload::Reject {
            reason: Some(reason),
        } => reason,
        DecisionResponsePayload::Defer { until: Some(until) } => format!("{selected}: {until}"),
        _ => selected.to_owned(),
    };
    let note = context
        .get("note")
        .and_then(serde_json::Value::as_str)
        .filter(|note| !note.trim().is_empty());
    Some(match note {
        Some(note) => format!("{answer}\n\n{note}"),
        None => answer,
    })
}

/// Answers saved before beta.74 carry no display text or sender. The context of the wake that
/// started their run says what the person saw; the model input stays as saved.
pub(crate) fn restore_answer_display(message: &mut Message, context: &str) {
    let saved = message.role() == Role::User
        && message.display_text().is_none()
        && message.sender_label().is_none()
        && matches!(message.content(), [ContentBlock::Text { text }]
            if text.ends_with(&format!("\n{context}")));
    if !saved {
        return;
    }
    let data = serde_json::from_str(context).ok();
    let shown = answer_context_message(context, data.as_ref());
    // A cancelled question has nothing to display: it was never an answer.
    let Some(display) = shown.display_text() else {
        return;
    };
    let mut restored = message.clone().with_display_text(display.to_owned());
    if let Some(label) = shown.sender_label() {
        restored = restored.with_sender_label(label.to_owned());
    }
    *message = restored;
}

fn cancellation_context_messages(context: &str) -> [Message; 2] {
    let framing = Message::from_text(Role::System, CANCELLED_QUESTION);
    let data = Message::from_text(
        Role::User,
        format!("Ask-user cancellation metadata (no answer):\n{context}"),
    );
    [framing, data]
}

/// The results in a saved shell completion, as the model reads them.
fn command_results_text(context: &serde_json::Value) -> String {
    let results = context["results"].as_array().map_or(&[][..], Vec::as_slice);
    results
        .iter()
        .map(|entry| {
            let result = &entry["result"];
            format!(
                "{COMMAND_FINISHED} status {}; exit code {}; {} bytes of output. Its durable result is:\n{}",
                result["status"].as_str().unwrap_or("unknown"),
                result["exit_code"]
                    .as_i64()
                    .map_or("none".to_owned(), |code| code.to_string()),
                result["output_bytes"].as_u64().unwrap_or(0),
                result
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A finished command's results as the running turn that started it reads them.
pub(crate) fn command_result_message(id: MessageId, context: &str) -> Message {
    let context = serde_json::from_str(context).unwrap_or_default();
    Message::new(
        id,
        Role::User,
        vec![ContentBlock::Text {
            text: command_results_text(&context),
        }],
    )
    .with_sender_label(COMMAND_SENDER.to_owned())
}

fn apply_continuation_context(messages: &mut Vec<Message>, context: &str) {
    let data = serde_json::from_str::<serde_json::Value>(context).ok();
    if let Some(data) = data
        .as_ref()
        .filter(|value| value["kind"] == "shell_completion")
    {
        // This turn did not contain the original assistant tool call, so a Tool result would be
        // rejected by providers that enforce tool-call pairing. Preserve the completion as a
        // normal continuation message instead; it must never cause the command to run again.
        messages.push(Message::from_text(Role::User, command_results_text(data)));
    } else if data
        .as_ref()
        .is_some_and(|value| value["kind"] == "cancelled")
    {
        let [framing, data] = cancellation_context_messages(context);
        messages.insert(0, framing);
        messages.push(data);
    } else {
        messages.push(answer_context_message(context, data.as_ref()));
    }
}

/// Trusted host configuration and durable wake identity for one automatic work dispatch.
#[derive(Clone, Debug)]
pub struct WakeDispatchInput {
    pub project: Option<ProjectId>,
    pub wake: WakeIntent,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

/// Why a wake cannot currently be dispatched without changing durable wake state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeUnavailableReason {
    ExecutorUnavailable,
    Backoff,
    MissingWorkInput,
    ProviderSettingsUnavailable,
    RouteUnavailable,
}

/// Result of checking and dispatching one pending wake.
#[derive(Clone, Debug)]
pub enum WakeDispatchOutcome {
    Dispatched {
        wake: WakeId,
    },
    Unavailable {
        wake: WakeId,
        reason: WakeUnavailableReason,
    },
    Stopped {
        wake: WakeId,
        reason: hull_core::WakeStopReason,
    },
}

/// Durable admission and authoritative completion for a dispatched wake run.
/// Dropping this receipt does not cancel an admitted run.
pub struct WakeDispatchDelivery {
    /// Durable wake identity admitted for this run.
    pub wake: WakeId,
    /// Receipt for the durable run admission.
    pub admitted: super::RunAdmitted,
    /// Authoritative result of the provider turn; dropping it does not cancel the run.
    pub completion: tokio::sync::oneshot::Receiver<Result<(), RuntimeError>>,
}

/// Result of dispatching a wake without waiting for its provider turn to finish.
pub enum WakeDispatchStart {
    Dispatched {
        wake: WakeId,
        delivery: WakeDispatchDelivery,
    },
    Unavailable {
        wake: WakeId,
        reason: WakeUnavailableReason,
    },
    Stopped {
        wake: WakeId,
        reason: hull_core::WakeStopReason,
    },
}

enum WakeDispatchExecution {
    Finished(WakeDispatchOutcome),
    Admitted(WakeDispatchDelivery),
}

fn chat_generation_input(
    input: WakeDispatchInput,
    route_registry: super::RouteRegistry,
    work: Option<(hull_core::Scope, hull_core::TaskId)>,
) -> Result<crate::generation_payload::GenerateInnerInput, RuntimeError> {
    let context = input
        .wake
        .continuation_context
        .ok_or(RuntimeError::from_store(StoreError::Run(
            hull_store::RunErrorKind::WakeNotEligible,
        )))?;
    let mut messages = Vec::new();
    apply_continuation_context(&mut messages, &context);
    let seat = match input.wake.target {
        hull_core::WakeTarget::Host { seat, .. }
        | hull_core::WakeTarget::ProjectChat { seat, .. } => seat,
        hull_core::WakeTarget::Project { .. } => {
            return Err(RuntimeError::from_store(StoreError::Run(
                hull_store::RunErrorKind::WakeNotEligible,
            )));
        }
    };
    Ok(crate::generation_payload::GenerateInnerInput {
        run: RunId::new(),
        work,
        owner: seat,
        route_id: None,
        messages,
        max_output_tokens: input.max_output_tokens,
        effort: input.effort,
        wake_admission: Some((input.wake.id, Some(context.clone()))),
        route_registry: Some(route_registry),
        persist_user_turn: true,
        pending_message: None,
        admission_receipt: None,
        submission_receipt: None,
    })
}

impl Runtime {
    /// Reads one bounded page of due wakes in stable wake-ID order.
    ///
    /// Continue with `page.next_cursor` until it is `None`, then restart from the beginning on
    /// the next poll. Use one injected `now` for all pages in a scan so an unavailable early wake
    /// cannot prevent later due work from being visited.
    ///
    /// # Errors
    /// Returns a Store or blocking-worker error when the page cannot be loaded or the cursor is
    /// invalid for this project.
    pub async fn pending_wakes_due_page(
        &self,
        project: ProjectId,
        now: Timestamp,
        after: Option<WakeId>,
        limit: usize,
    ) -> Result<DueWakePage, RuntimeError> {
        self.store_call(move |store| store.pending_wakes_due_page(project, now, after, limit))
            .await
    }

    /// Reads one bounded page of due project-free Hull continuation wakes.
    ///
    /// # Errors
    /// Returns a Store or blocking-worker error if the page cannot be loaded.
    pub async fn pending_host_wakes_due_page(
        &self,
        now: Timestamp,
        after: Option<WakeId>,
        limit: usize,
    ) -> Result<DueWakePage, RuntimeError> {
        self.store_call(move |store| store.pending_host_wakes_due_page(now, after, limit))
            .await
    }

    /// Reads one bounded page of projects with eligible due wakes.
    ///
    /// # Errors
    /// Returns a Store or blocking-worker error when the page cannot be loaded.
    pub async fn pending_wake_projects_due_page(
        &self,
        now: Timestamp,
        after: Option<ProjectId>,
        limit: usize,
    ) -> Result<DueWakeProjectPage, RuntimeError> {
        self.store_call(move |store| store.pending_wake_projects_due_page(now, after, limit))
            .await
    }

    /// Returns due, still-owed wake intents in deterministic Store order.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when the wake page cannot be loaded.
    pub async fn pending_wakes_due(
        &self,
        project: ProjectId,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, RuntimeError> {
        self.store_call(move |store| store.pending_wakes_due(project, now, limit))
            .await
    }

    /// Verifies a task's authored execution input before dispatching it through normal Generate
    /// machinery. Generate admission consumes the wake atomically with the run.
    ///
    /// # Errors
    /// Returns an error if a Store or Runtime operation fails after preflight, or the run cannot be
    /// admitted.
    pub async fn dispatch_wake(
        &self,
        input: WakeDispatchInput,
    ) -> Result<WakeDispatchOutcome, RuntimeError> {
        match self.dispatch_wake_internal(input, true).await? {
            WakeDispatchExecution::Finished(outcome) => Ok(outcome),
            WakeDispatchExecution::Admitted(_) => Err(RuntimeError::StoreWorkerFailed),
        }
    }

    /// Dispatches a pending wake and returns after its run is durably admitted.
    ///
    /// The completion receipt remains authoritative after the method returns. Dropping it does not
    /// cancel the run. Runtime shutdown still drains or cancels the admitted generation.
    ///
    /// # Errors
    /// Returns an error if preflight or durable admission fails.
    pub async fn dispatch_wake_until_admitted(
        &self,
        input: WakeDispatchInput,
    ) -> Result<WakeDispatchStart, RuntimeError> {
        match self.dispatch_wake_internal(input, false).await? {
            WakeDispatchExecution::Admitted(delivery) => Ok(WakeDispatchStart::Dispatched {
                wake: delivery.wake,
                delivery,
            }),
            WakeDispatchExecution::Finished(WakeDispatchOutcome::Unavailable { wake, reason }) => {
                Ok(WakeDispatchStart::Unavailable { wake, reason })
            }
            WakeDispatchExecution::Finished(WakeDispatchOutcome::Stopped { wake, reason }) => {
                Ok(WakeDispatchStart::Stopped { wake, reason })
            }
            WakeDispatchExecution::Finished(WakeDispatchOutcome::Dispatched { .. }) => {
                Err(RuntimeError::StoreWorkerFailed)
            }
        }
    }

    async fn dispatch_wake_internal(
        &self,
        input: WakeDispatchInput,
        wait_for_completion: bool,
    ) -> Result<WakeDispatchExecution, RuntimeError> {
        let operation = self.begin_public_operation()?;
        let (project, task, seat) = match input.wake.target {
            hull_core::WakeTarget::Host { source_run, seat } => {
                return self
                    .dispatch_host_wake(input, source_run, seat, wait_for_completion, operation)
                    .await;
            }
            hull_core::WakeTarget::Project {
                project,
                task,
                seat,
            } => (project, task, seat),
            hull_core::WakeTarget::ProjectChat { .. } => {
                return self
                    .dispatch_project_chat_wake(input, wait_for_completion, operation)
                    .await;
            }
        };
        // Checked first, so the compaction lock is never taken while holding active runs.
        if self.compaction(seat) == Some(crate::CompactionKind::Manual)
            || self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .values()
                .any(|active| active.project == Some(project) && active.owner == seat)
        {
            return Err(RuntimeError::from_store(StoreError::Run(
                hull_store::RunErrorKind::OwnerBusy,
            )));
        }
        let wake_id = input.wake.id;
        if input.project != Some(project) || input.wake.state != WakeState::Pending {
            return Ok(WakeDispatchExecution::Finished(
                WakeDispatchOutcome::Unavailable {
                    wake: wake_id,
                    reason: WakeUnavailableReason::ExecutorUnavailable,
                },
            ));
        }
        if input
            .wake
            .next_attempt_at
            .is_some_and(|next_attempt_at| next_attempt_at > Timestamp::now())
        {
            return Ok(WakeDispatchExecution::Finished(
                WakeDispatchOutcome::Unavailable {
                    wake: wake_id,
                    reason: WakeUnavailableReason::Backoff,
                },
            ));
        }

        let route_registry = match self.seat_wake_route(Some(project), seat).await? {
            Ok(registry) => registry,
            Err(reason) => {
                return Ok(WakeDispatchExecution::Finished(
                    WakeDispatchOutcome::Unavailable {
                        wake: wake_id,
                        reason,
                    },
                ));
            }
        };

        let work_snapshot = self
            .store_call(move |store| {
                store.work_snapshot(project, task, workflows::WORK_SNAPSHOT_LIMIT)
            })
            .await;
        let (scope, mut messages) = match work_snapshot {
            Ok(snapshot) => {
                if snapshot.owner != seat || snapshot.state != TaskState::Pending {
                    return Ok(WakeDispatchExecution::Finished(
                        WakeDispatchOutcome::Unavailable {
                            wake: wake_id,
                            reason: WakeUnavailableReason::ExecutorUnavailable,
                        },
                    ));
                }
                let Some(messages) = snapshot.input else {
                    return Ok(WakeDispatchExecution::Finished(
                        WakeDispatchOutcome::Unavailable {
                            wake: wake_id,
                            reason: WakeUnavailableReason::MissingWorkInput,
                        },
                    ));
                };
                (snapshot.scope, messages)
            }
            Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Work(
                hull_store::WorkErrorKind::NotFound,
            )))) if input.wake.continuation_context.is_some() => {
                let messages = match self
                    .store_call(move |store| store.task_input(project, task))
                    .await
                {
                    Ok(Some(messages)) => messages,
                    Ok(None)
                    | Err(RuntimeError::Store(RuntimeStoreFailure(
                        StoreError::Work(hull_store::WorkErrorKind::TaskNotFound)
                        | StoreError::Project(hull_store::ProjectErrorKind::NotFound),
                    ))) => {
                        return Ok(WakeDispatchExecution::Finished(
                            WakeDispatchOutcome::Unavailable {
                                wake: wake_id,
                                reason: WakeUnavailableReason::MissingWorkInput,
                            },
                        ));
                    }
                    Err(error) => return Err(error),
                };
                let scope = hull_core::Scope::new(project, None, None).map_err(|source| {
                    RuntimeError::from_store(StoreError::caused(
                        StoreError::Persistence(hull_store::PersistenceError::MalformedRecord),
                        source,
                    ))
                })?;
                (scope, messages)
            }
            Err(error) => return Err(error),
        };
        if let Some(context) = input.wake.continuation_context.as_deref() {
            apply_continuation_context(&mut messages, context);
        }

        // The requester is remembered across the Inbox pause, so the resumed run answers it.
        let run = RunId::new();
        let reply = Some(FinalAnswer {
            run,
            project,
            tasks: vec![task],
            seat,
        });
        let request = crate::generation_payload::GenerateInnerInput {
            run,
            work: Some((scope, task)),
            owner: seat,
            route_id: None,
            messages,
            max_output_tokens: input.max_output_tokens,
            effort: input.effort,
            wake_admission: Some((wake_id, input.wake.continuation_context.clone())),
            route_registry: Some(route_registry),
            // Preserve the verified answer with its continuation run so later scoped history
            // can distinguish it from a model assertion.
            persist_user_turn: input.wake.continuation_context.is_some(),
            pending_message: None,
            admission_receipt: None,
            submission_receipt: None,
        };
        self.generate_wake_dispatch(request, wake_id, wait_for_completion, operation, reply)
            .await
    }

    async fn generate_wake_dispatch(
        &self,
        mut request: crate::generation_payload::GenerateInnerInput,
        wake: WakeId,
        wait_for_completion: bool,
        operation: TaskTrackerToken,
        reply: Option<FinalAnswer>,
    ) -> Result<WakeDispatchExecution, RuntimeError> {
        if wait_for_completion {
            let _operation = operation;
            let result = self.generate_operation(request).await;
            if let Some(reply) = reply {
                self.send_final_answer(reply).await;
            }
            result?;
            return Ok(WakeDispatchExecution::Finished(
                WakeDispatchOutcome::Dispatched { wake },
            ));
        }

        let (admission_sender, admitted) = tokio::sync::oneshot::channel();
        let (completion_sender, mut completion) = tokio::sync::oneshot::channel();
        request.admission_receipt = Some(admission_sender);
        let runtime = self.clone();
        drop(tokio::spawn(async move {
            let _operation = operation;
            let result = runtime.generate_operation(request).await;
            if let Some(reply) = reply {
                runtime.send_final_answer(reply).await;
            }
            drop(completion_sender.send(result));
        }));
        let admitted = crate::confirm_run_admission(admitted, &mut completion)
            .await
            .map_err(|failure| match failure {
                crate::RunAdmissionFailure::Rejected(error) => error,
                crate::RunAdmissionFailure::Unconfirmed
                | crate::RunAdmissionFailure::WorkerStopped => RuntimeError::StoreWorkerFailed,
            })?;
        Ok(WakeDispatchExecution::Admitted(WakeDispatchDelivery {
            wake,
            admitted,
            completion,
        }))
    }

    async fn seat_wake_route(
        &self,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
    ) -> Result<Result<super::RouteRegistry, WakeUnavailableReason>, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        if registry
            .host_settings
            .as_ref()
            .is_some_and(|settings| settings.provider_config_unavailable)
        {
            return Ok(Err(WakeUnavailableReason::ProviderSettingsUnavailable));
        }
        let route = match self.resolve_seat_route(&registry, project, seat).await {
            Ok(route) => route,
            Err(RuntimeError::SeatModelRouteUnavailable) => {
                return Ok(Err(WakeUnavailableReason::RouteUnavailable));
            }
            Err(error) => return Err(error),
        };
        let route_id = RouteId::from(route.account.as_str());
        if !Self::wake_route_ready(&registry, &route_id) {
            return Ok(Err(WakeUnavailableReason::RouteUnavailable));
        }
        Ok(Ok(registry))
    }

    fn chat_wake_preflight(
        &self,
        input: &WakeDispatchInput,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
    ) -> Result<Option<WakeUnavailableReason>, RuntimeError> {
        if input.project != project || input.wake.state != WakeState::Pending {
            return Ok(Some(WakeUnavailableReason::ExecutorUnavailable));
        }
        if input
            .wake
            .next_attempt_at
            .is_some_and(|at| at > Timestamp::now())
        {
            return Ok(Some(WakeUnavailableReason::Backoff));
        }
        // Checked first, so the compaction lock is never taken while holding active runs.
        if self.compaction(seat) == Some(crate::CompactionKind::Manual)
            || self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .values()
                .any(|active| active.project == project && active.owner == seat)
        {
            return Err(RuntimeError::from_store(StoreError::Run(
                hull_store::RunErrorKind::OwnerBusy,
            )));
        }
        Ok(None)
    }

    async fn stop_unresumable_chat_wake(
        &self,
        input: &WakeDispatchInput,
        project: Option<ProjectId>,
        state: hull_core::RunState,
    ) -> Result<Option<WakeDispatchOutcome>, RuntimeError> {
        let wake = input.wake.id;
        if state == hull_core::RunState::Running {
            return Ok(Some(WakeDispatchOutcome::Unavailable {
                wake,
                reason: WakeUnavailableReason::ExecutorUnavailable,
            }));
        }
        if state == hull_core::RunState::Completed {
            return Ok(None);
        }
        let expected = input.wake.clone();
        self.store_change(project, input.wake.decision, move |store| {
            store.stop_interrupted_chat_wake(&expected)
        })
        .await?;
        Ok(Some(WakeDispatchOutcome::Stopped {
            wake,
            reason: hull_core::WakeStopReason::SourceInterrupted,
        }))
    }

    async fn project_chat_wake_source(
        &self,
        project: ProjectId,
        source_run: RunId,
        seat: hull_core::SeatId,
    ) -> Result<Option<(hull_core::TaskId, hull_core::RunState)>, RuntimeError> {
        let source = self
            .store_call(move |store| store.run_record(Some(project), source_run))
            .await?;
        let Some(source) = source else {
            return Ok(None);
        };
        let Some(task) = source.context.task() else {
            return Ok(None);
        };
        if source.context.project() != Some(project) || source.context.owner != seat {
            return Ok(None);
        }
        Ok(Some((task, source.state)))
    }

    async fn dispatch_project_chat_wake(
        &self,
        input: WakeDispatchInput,
        wait_for_completion: bool,
        operation: TaskTrackerToken,
    ) -> Result<WakeDispatchExecution, RuntimeError> {
        let hull_core::WakeTarget::ProjectChat {
            project,
            source_run,
            seat,
        } = input.wake.target
        else {
            return Err(RuntimeError::from_store(StoreError::Run(
                hull_store::RunErrorKind::WakeNotEligible,
            )));
        };
        let wake = input.wake.id;
        let unavailable = |reason| WakeDispatchOutcome::Unavailable { wake, reason };
        if let Some(reason) = self.chat_wake_preflight(&input, Some(project), seat)? {
            return Ok(WakeDispatchExecution::Finished(unavailable(reason)));
        }
        if input.wake.continuation_context.is_none() {
            return Ok(WakeDispatchExecution::Finished(unavailable(
                WakeUnavailableReason::MissingWorkInput,
            )));
        }
        let Some((task, source_state)) = self
            .project_chat_wake_source(project, source_run, seat)
            .await?
        else {
            return Ok(WakeDispatchExecution::Finished(unavailable(
                WakeUnavailableReason::ExecutorUnavailable,
            )));
        };
        if let Some(outcome) = self
            .stop_unresumable_chat_wake(&input, Some(project), source_state)
            .await?
        {
            return Ok(WakeDispatchExecution::Finished(outcome));
        }
        let registry = match self.seat_wake_route(Some(project), seat).await? {
            Ok(registry) => registry,
            Err(reason) => return Ok(WakeDispatchExecution::Finished(unavailable(reason))),
        };
        let request = chat_generation_input(
            input,
            registry,
            Some((hull_core::Scope::of_project(project), task)),
        )?;
        self.generate_wake_dispatch(request, wake, wait_for_completion, operation, None)
            .await
    }

    async fn dispatch_host_wake(
        &self,
        input: WakeDispatchInput,
        source_run: RunId,
        seat: hull_core::SeatId,
        wait_for_completion: bool,
        operation: TaskTrackerToken,
    ) -> Result<WakeDispatchExecution, RuntimeError> {
        let wake = input.wake.id;
        let unavailable = |reason| WakeDispatchOutcome::Unavailable { wake, reason };
        if let Some(reason) = self.chat_wake_preflight(&input, None, seat)? {
            return Ok(WakeDispatchExecution::Finished(unavailable(reason)));
        }
        if input.wake.continuation_context.is_none() {
            return Ok(WakeDispatchExecution::Finished(unavailable(
                WakeUnavailableReason::MissingWorkInput,
            )));
        }
        let source = self
            .store_call(move |store| store.run_record(None, source_run))
            .await?;
        let Some(source) = source.filter(|source| source.context.owner == seat) else {
            return Ok(WakeDispatchExecution::Finished(unavailable(
                WakeUnavailableReason::ExecutorUnavailable,
            )));
        };
        if let Some(outcome) = self
            .stop_unresumable_chat_wake(&input, None, source.state)
            .await?
        {
            return Ok(WakeDispatchExecution::Finished(outcome));
        }
        let registry = match self.seat_wake_route(None, seat).await? {
            Ok(registry) => registry,
            Err(reason) => return Ok(WakeDispatchExecution::Finished(unavailable(reason))),
        };
        let request = chat_generation_input(input, registry, None)?;
        self.generate_wake_dispatch(request, wake, wait_for_completion, operation, None)
            .await
    }

    fn wake_route_ready(registry: &super::RouteRegistry, route_id: &RouteId) -> bool {
        registry
            .routes
            .get(route_id)
            .is_some_and(|route| registry.providers.contains_key(&route.provider))
    }

    /// Persists either a bounded exponential retry time or a durable stopped state for a failed wake.
    ///
    /// Exhausted or non-retryable failures persist a terminal stopped state. Store revision CAS
    /// prevents a stale failure report from overwriting a concurrent claim or retry update.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when retry persistence conflicts or fails.
    pub async fn defer_wake_failure(
        &self,
        wake: WakeIntent,
        failure: WakeFailure,
        now: Timestamp,
    ) -> Result<Option<Timestamp>, RuntimeError> {
        let retryable = !matches!(failure, WakeFailure::Cancelled);
        let decision = decide_wake_retry(now, wake.attempts.saturating_add(1), retryable);
        let _operation = self.begin_public_operation()?;
        let (project, seat) = match wake.target {
            hull_core::WakeTarget::Project { project, seat, .. }
            | hull_core::WakeTarget::ProjectChat { project, seat, .. } => (Some(project), seat),
            hull_core::WakeTarget::Host { seat, .. } => (None, seat),
        };
        let persistence = match decision {
            Some(next_attempt_at) => {
                self.store_change(project, None, move |store| {
                    store.defer_wake(
                        project,
                        wake.id,
                        seat,
                        wake.revision,
                        next_attempt_at,
                        failure,
                    )
                })
                .await
            }
            None => {
                self.store_change(project, None, move |store| {
                    store.stop_wake(
                        project,
                        wake.id,
                        seat,
                        wake.revision,
                        if failure == WakeFailure::Cancelled {
                            WakeStopReason::Cancelled
                        } else {
                            WakeStopReason::AttemptsExhausted
                        },
                        failure,
                    )
                })
                .await
            }
        };
        persistence?;
        Ok(decision)
    }
}

#[cfg(test)]
mod handoff_message_tests {
    use super::*;

    #[test]
    fn inbox_answers_keep_their_source_and_note() {
        for (source, sender) in [
            ("manual", None),
            ("away", Some("Hull, while you were away")),
        ] {
            let context = serde_json::json!({
                "source": source,
                "response": DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("North".into()),
                },
                "note": "Shortest route",
            })
            .to_string();
            let mut messages = Vec::new();
            apply_continuation_context(&mut messages, &context);
            let [message] = messages.as_slice() else {
                panic!("expected one continuation message");
            };
            assert_eq!(message.display_text(), Some("North\n\nShortest route"));
            assert_eq!(message.sender_label(), sender);

            let [ContentBlock::Text { text }] = message.content() else {
                panic!("expected text");
            };
            let mut earlier = Message::from_text(Role::User, text);
            restore_answer_display(&mut earlier, &context);
            assert_eq!(earlier.display_text(), message.display_text());
            assert_eq!(earlier.sender_label(), sender);
            assert_eq!(earlier.content(), message.content());
        }
    }

    #[test]
    fn cancelled_decision_is_never_presented_as_an_answer() {
        let context = r#"{"kind":"cancelled","answer_supplied":false,"safe_next_step":"Do not infer an answer."}"#;

        let mut messages = Vec::new();
        apply_continuation_context(&mut messages, context);
        let [framing, data] = messages.as_slice() else {
            panic!("expected cancellation framing and metadata");
        };

        assert_eq!(framing.role(), Role::System);
        assert_eq!(data.role(), Role::User);
        assert!(framing.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains("not an answer") && text.contains("do not infer one"))
        }));
        assert!(data.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains("cancellation metadata") && !text.contains("answered your earlier question"))
        }));
    }
}
