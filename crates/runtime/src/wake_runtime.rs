use super::{
    CommandId, DueWakePage, HostProviderRouteSettings, ProjectId, ProviderEffort, RouteId, RunId,
    Runtime, RuntimeError, StoreError, Timestamp, WakeFailure, WakeId, WakeIntent,
    WakeRetryDecision, WakeState, WakeStopReason, wake_backoff, workflows,
};
use hull_core::TaskState;
use hull_core::{ContentBlock, Message, MessageId, Role};

fn answer_context_message(context: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: format!(
                "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{context}"
            ),
        }],
    )
}

fn is_cancellation_context(context: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(context)
        .ok()
        .and_then(|value| {
            value
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .is_some_and(|kind| kind == "cancelled")
}

fn cancellation_context_messages(context: &str) -> [Message; 2] {
    let framing = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "The following user message records a cancelled ask-user decision. It is not an answer. No answer was supplied, so do not infer one. Reassess whether the task can safely continue; otherwise ask a new question or report what remains blocked. Follow the original task and higher-priority instructions.".into(),
        }],
    );
    let data = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: format!("Ask-user cancellation metadata (no answer):\n{context}"),
        }],
    );
    [framing, data]
}

fn apply_continuation_context(messages: &mut Vec<Message>, context: &str) {
    if is_cancellation_context(context) {
        let [framing, data] = cancellation_context_messages(context);
        messages.insert(0, framing);
        messages.push(data);
    } else {
        messages.push(answer_context_message(context));
    }
}

#[cfg(test)]
mod handoff_message_tests {
    use super::*;

    #[test]
    fn answer_context_message_preserves_question_and_response() {
        let context = r#"{"question":"Which route?","response":{"kind":"choose","value":{"kind":"text","value":"safe"}}}"#;

        let message = answer_context_message(context);

        assert_eq!(message.role(), Role::User);
        assert!(message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains("Which route?") && text.contains("safe"))
        }));
    }

    #[test]
    fn cancelled_decision_is_never_presented_as_an_answer() {
        let context = r#"{"kind":"cancelled","answer_supplied":false,"safe_next_step":"Do not infer an answer."}"#;

        let [framing, data] = cancellation_context_messages(context);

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

/// Trusted host configuration and durable wake identity for one automatic work dispatch.
/// `route` is a compatibility snapshot used only when the Runtime has no
/// host route settings. Normal route selection comes from the target seat's persisted selection.
#[derive(Clone, Debug)]
pub struct WakeDispatchInput {
    pub project: Option<ProjectId>,
    pub wake: WakeIntent,
    pub generate_command_id: CommandId,
    pub route: Option<RouteId>,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

/// Why a wake cannot currently be dispatched without changing durable wake state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeUnavailableReason {
    ExecutorUnavailable,
    Backoff,
    MissingWorkInput,
    InvalidWorkInput,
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

/// Outcome of preserving or deferring a wake after a failed dispatch.
#[derive(Debug)]
pub enum WakeRecoveryOutcome {
    /// The current state is not an operational failure and remains pending.
    LeavePending,
    /// The host wake is no longer due, or its revision has changed.
    Unchanged,
    /// The host wake page cursor did not advance; remaining wakes are untouched.
    CursorStalled,
    /// The retry decision was durably persisted.
    Deferred(WakeRetryDecision),
    /// Reading the current host wake failed.
    ReadFailed(RuntimeError),
    /// Persisting the retry decision failed.
    PersistFailed(RuntimeError),
}

type ProjectWakeRoute = (
    super::RouteRegistry,
    RouteId,
    hull_store::SeatModelAdmission,
);

fn chat_generation_input(
    input: WakeDispatchInput,
    source_run: RunId,
    route: (
        RouteId,
        super::RouteRegistry,
        Option<hull_store::SeatModelAdmission>,
    ),
    work: Option<(hull_core::Scope, hull_core::TaskId)>,
) -> Result<crate::generation_payload::GenerateInnerInput, RuntimeError> {
    let context = input
        .wake
        .continuation_context
        .ok_or(RuntimeError::Store(StoreError::WakeNotEligible))?;
    let target = if work.is_some() {
        hull_store::WakeAdmissionTarget::ProjectChat {
            source_run,
            context: context.clone(),
        }
    } else {
        hull_store::WakeAdmissionTarget::Host {
            source_run,
            context: context.clone(),
        }
    };
    let mut messages = Vec::new();
    apply_continuation_context(&mut messages, &context);
    let seat = match input.wake.target {
        hull_core::WakeTarget::Host { seat, .. }
        | hull_core::WakeTarget::ProjectChat { seat, .. } => seat,
        hull_core::WakeTarget::Project { .. } => {
            return Err(RuntimeError::Store(StoreError::WakeNotEligible));
        }
    };
    Ok(crate::generation_payload::GenerateInnerInput {
        run: RunId::new(),
        work,
        owner: seat,
        route_id: Some(route.0),
        messages,
        max_output_tokens: input.max_output_tokens,
        effort: input.effort,
        wake_admission: Some(hull_store::WakeGenerateAdmission {
            wake: input.wake.id,
            target,
        }),
        route_registry: Some(route.1),
        use_seat_model_selection: true,
        seat_model_admission: route.2,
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
        let _operation = self.begin_public_operation()?;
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
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.pending_host_wakes_due_page(now, after, limit))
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
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.pending_wakes_due(project, now, limit))
            .await
    }

    /// Verifies a task's authored execution input before dispatching it through normal Generate
    /// machinery. Generate admission consumes the wake atomically with the run.
    ///
    /// # Errors
    /// Returns an error if a Store or Runtime operation fails after preflight, or the run cannot be
    /// admitted.
    #[expect(
        clippy::too_many_lines,
        reason = "Wake dispatch coordinates admission, generation, and completion for one wake."
    )]
    pub async fn dispatch_wake(
        &self,
        input: WakeDispatchInput,
    ) -> Result<WakeDispatchOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let (project, task, seat) = match input.wake.target {
            hull_core::WakeTarget::Host { source_run, seat } => {
                return self.dispatch_host_wake(input, source_run, seat).await;
            }
            hull_core::WakeTarget::Project {
                project,
                task,
                seat,
            } => (project, task, seat),
            hull_core::WakeTarget::ProjectChat { .. } => {
                return self.dispatch_project_chat_wake(input).await;
            }
        };
        if self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .values()
            .any(|active| active.project == Some(project) && active.owner == seat)
        {
            return Err(RuntimeError::Store(StoreError::OwnerBusy));
        }
        let wake_id = input.wake.id;
        if input.project != Some(project) || input.wake.state != WakeState::Pending {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::ExecutorUnavailable,
            });
        }
        if input
            .wake
            .next_attempt_at
            .is_some_and(|next_attempt_at| next_attempt_at > Timestamp::now())
        {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::Backoff,
            });
        }

        let (route_registry, selected_route_id, seat_model_admission) = match self
            .seat_wake_route(Some(project), seat, input.route.clone())
            .await?
        {
            Ok(route) => route,
            Err(reason) => {
                return Ok(WakeDispatchOutcome::Unavailable {
                    wake: wake_id,
                    reason,
                });
            }
        };

        let work_snapshot = self
            .store_call(move |store| {
                store.work_snapshot(project, task, workflows::WORK_SNAPSHOT_LIMIT)
            })
            .await;
        let (scope, pin, expected_source_task) = match work_snapshot {
            Ok(snapshot) => {
                if snapshot.task != task || snapshot.scope.project() != project {
                    return Ok(WakeDispatchOutcome::Unavailable {
                        wake: wake_id,
                        reason: WakeUnavailableReason::ExecutorUnavailable,
                    });
                }
                if snapshot.owner != seat || snapshot.state != TaskState::Pending {
                    return Ok(WakeDispatchOutcome::Unavailable {
                        wake: wake_id,
                        reason: WakeUnavailableReason::ExecutorUnavailable,
                    });
                }
                let Some(pin) = snapshot.execution_input else {
                    return Ok(WakeDispatchOutcome::Unavailable {
                        wake: wake_id,
                        reason: WakeUnavailableReason::MissingWorkInput,
                    });
                };
                (snapshot.scope, pin, Some(task))
            }
            Err(RuntimeError::Store(StoreError::WorkNotFound))
                if input.wake.continuation_context.is_some() =>
            {
                let input_project = project;
                let input_task = task;
                let pin = match self
                    .store_call(move |store| {
                        store.task_execution_input_pin(input_project, input_task)
                    })
                    .await
                {
                    Ok(Some(pin)) => pin,
                    Ok(None)
                    | Err(RuntimeError::Store(
                        StoreError::TaskNotFound | StoreError::ProjectNotFound,
                    )) => {
                        return Ok(WakeDispatchOutcome::Unavailable {
                            wake: wake_id,
                            reason: WakeUnavailableReason::MissingWorkInput,
                        });
                    }
                    Err(error) => return Err(error),
                };
                let scope = hull_core::Scope::new(project, None, None).map_err(|source| {
                    RuntimeError::Store(StoreError::caused(StoreError::MalformedRecord, source))
                })?;
                (scope, pin, None)
            }
            Err(error) => return Err(error),
        };
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = pin.artifact.clone();
        let mut messages = match self
            .blocking_call(move || {
                workflows::read_work_execution_input(&artifact_root, project, &artifact)
            })
            .await
        {
            Ok(input) => input.messages,
            Err(RuntimeError::ArtifactWrite | RuntimeError::InvalidWorkExecutionInput) => {
                return Ok(WakeDispatchOutcome::Unavailable {
                    wake: wake_id,
                    reason: WakeUnavailableReason::InvalidWorkInput,
                });
            }
            Err(error) => return Err(error),
        };
        if let Some(context) = input.wake.continuation_context.as_deref() {
            apply_continuation_context(&mut messages, context);
        }

        let wake_admission = hull_store::WakeGenerateAdmission {
            wake: wake_id,
            target: hull_store::WakeAdmissionTarget::Project {
                input: pin.artifact,
                expected_source_task,
            },
        };
        self.generate_operation(crate::generation_payload::GenerateInnerInput {
            run: RunId::new(),
            work: Some((scope, task)),
            owner: seat,
            route_id: Some(selected_route_id),
            messages,
            max_output_tokens: input.max_output_tokens,
            effort: input.effort,
            wake_admission: Some(wake_admission),
            route_registry: Some(route_registry),
            use_seat_model_selection: true,
            seat_model_admission: Some(seat_model_admission),
            persist_user_turn: false,
            pending_message: None,
            admission_receipt: None,
            submission_receipt: None,
        })
        .await?;
        Ok(WakeDispatchOutcome::Dispatched { wake: wake_id })
    }

    async fn seat_wake_route(
        &self,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
        fallback: Option<RouteId>,
    ) -> Result<Result<ProjectWakeRoute, WakeUnavailableReason>, RuntimeError> {
        let mut registry = self.route_registry_snapshot()?;
        if registry.host_settings.is_none()
            && let Some(route) = fallback
        {
            registry.host_settings = Some(HostProviderRouteSettings {
                default_route: Some(route.clone()),
                configured_routes: registry.routes.keys().cloned().collect(),
                ..HostProviderRouteSettings::default()
            });
        }
        if registry
            .host_settings
            .as_ref()
            .is_some_and(|settings| settings.provider_config_unavailable)
        {
            return Ok(Err(WakeUnavailableReason::ProviderSettingsUnavailable));
        }
        let selection = self
            .load_pinned_seat_model(project, seat, &registry)
            .await?;
        let (target, apply_pending) = crate::seat_model::admission_target(&selection);
        let target = target.clone();
        let route = match crate::seat_model::resolve_target_route(&registry, &target) {
            Ok(route) => route,
            Err(RuntimeError::SeatModelRouteUnavailable) => {
                if apply_pending {
                    self.fail_unavailable_pending_selection(
                        project,
                        seat,
                        selection.revision,
                        &target,
                    )
                    .await?;
                }
                return Ok(Err(WakeUnavailableReason::RouteUnavailable));
            }
            Err(error) => return Err(error),
        };
        let route_id = RouteId::from(route.route_id.as_str());
        if !Self::wake_route_ready(&registry, &route_id) {
            return Ok(Err(WakeUnavailableReason::RouteUnavailable));
        }
        Ok(Ok((
            registry,
            route_id,
            hull_store::SeatModelAdmission {
                expected_revision: selection.revision,
                route,
                target,
                apply_pending,
            },
        )))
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
        if self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .values()
            .any(|active| active.project == project && active.owner == seat)
        {
            return Err(RuntimeError::Store(StoreError::OwnerBusy));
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

    async fn dispatch_project_chat_wake(
        &self,
        input: WakeDispatchInput,
    ) -> Result<WakeDispatchOutcome, RuntimeError> {
        let hull_core::WakeTarget::ProjectChat {
            project,
            source_run,
            seat,
        } = input.wake.target
        else {
            return Err(RuntimeError::Store(StoreError::WakeNotEligible));
        };
        let wake = input.wake.id;
        let unavailable = |reason| WakeDispatchOutcome::Unavailable { wake, reason };
        if let Some(reason) = self.chat_wake_preflight(&input, Some(project), seat)? {
            return Ok(unavailable(reason));
        }
        if input.wake.continuation_context.is_none() {
            return Ok(unavailable(WakeUnavailableReason::MissingWorkInput));
        }
        let source = self
            .store_call(move |store| store.run_record(Some(project), source_run))
            .await?;
        let Some(source) = source else {
            return Ok(unavailable(WakeUnavailableReason::ExecutorUnavailable));
        };
        let Some(task) = source.context.task() else {
            return Ok(unavailable(WakeUnavailableReason::ExecutorUnavailable));
        };
        if source.context.project() != Some(project)
            || source.context.owner != seat
            || source.source_task_id.is_some()
        {
            return Ok(unavailable(WakeUnavailableReason::ExecutorUnavailable));
        }
        if let Some(outcome) = self
            .stop_unresumable_chat_wake(&input, Some(project), source.state)
            .await?
        {
            return Ok(outcome);
        }
        let (registry, route, selection) = match self
            .seat_wake_route(Some(project), seat, input.route.clone())
            .await?
        {
            Ok(route) => route,
            Err(reason) => return Ok(unavailable(reason)),
        };
        let request = chat_generation_input(
            input,
            source_run,
            (route, registry, Some(selection)),
            Some((hull_core::Scope::of_project(project), task)),
        )?;
        self.generate_operation(request).await?;
        Ok(WakeDispatchOutcome::Dispatched { wake })
    }

    async fn dispatch_host_wake(
        &self,
        input: WakeDispatchInput,
        source_run: RunId,
        seat: hull_core::SeatId,
    ) -> Result<WakeDispatchOutcome, RuntimeError> {
        let wake = input.wake.id;
        let unavailable = |reason| WakeDispatchOutcome::Unavailable { wake, reason };
        if let Some(reason) = self.chat_wake_preflight(&input, None, seat)? {
            return Ok(unavailable(reason));
        }
        if input.wake.continuation_context.is_none() {
            return Ok(unavailable(WakeUnavailableReason::MissingWorkInput));
        }
        let source = self
            .store_call(move |store| store.run_record(None, source_run))
            .await?;
        let Some(source) = source.filter(|source| source.context.owner == seat) else {
            return Ok(unavailable(WakeUnavailableReason::ExecutorUnavailable));
        };
        if let Some(outcome) = self
            .stop_unresumable_chat_wake(&input, None, source.state)
            .await?
        {
            return Ok(outcome);
        }
        let (registry, route, selection) = match self
            .seat_wake_route(None, seat, input.route.clone())
            .await?
        {
            Ok(route) => route,
            Err(reason) => return Ok(unavailable(reason)),
        };
        let request =
            chat_generation_input(input, source_run, (route, registry, Some(selection)), None)?;
        self.generate_operation(request).await?;
        Ok(WakeDispatchOutcome::Dispatched { wake })
    }

    fn wake_route_ready(registry: &super::RouteRegistry, route_id: &RouteId) -> bool {
        registry
            .routes
            .get(route_id)
            .is_some_and(|route| registry.providers.contains_key(&route.provider))
    }

    /// Marks a wake delivered after its external notification succeeds.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the wake is no longer pending.
    pub async fn mark_wake_delivered(
        &self,
        project: ProjectId,
        wake: WakeId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(Some(project), None, move |store| {
            store.mark_wake_delivered(project, wake)
        })
        .await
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
    ) -> Result<WakeRetryDecision, RuntimeError> {
        let retryable = !matches!(failure, WakeFailure::Cancelled);
        let decision =
            wake_backoff::decide_wake_retry(now, wake.attempts.saturating_add(1), retryable);
        let _operation = self.begin_public_operation()?;
        let (project, seat) = match wake.target {
            hull_core::WakeTarget::Project { project, seat, .. }
            | hull_core::WakeTarget::ProjectChat { project, seat, .. } => (Some(project), seat),
            hull_core::WakeTarget::Host { seat, .. } => (None, seat),
        };
        let persistence = match decision {
            WakeRetryDecision::RetryAt(next_attempt_at) => {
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
            WakeRetryDecision::Stop => {
                self.store_change(project, None, move |store| {
                    store.stop_wake(
                        project,
                        wake.id,
                        seat,
                        wake.revision,
                        WakeStopReason::AttemptsExhausted,
                    )
                })
                .await
            }
        };
        persistence?;
        Ok(decision)
    }

    /// Applies the existing retry policy after a wake dispatch error.
    ///
    /// Host wakes are reread before retry; project wakes use the attempted revision directly.
    /// A consumed or concurrently changed wake is never recreated by this operation.
    pub async fn recover_wake_dispatch_failure(
        &self,
        project: Option<ProjectId>,
        attempted: &WakeIntent,
        error: &RuntimeError,
        now: Timestamp,
    ) -> WakeRecoveryOutcome {
        if matches!(
            error,
            RuntimeError::Store(StoreError::OwnerBusy | StoreError::WakeNotEligible)
        ) || (project.is_some()
            && matches!(
                error,
                RuntimeError::Store(StoreError::WorkBlocked | StoreError::ProjectArchived)
            ))
        {
            return WakeRecoveryOutcome::LeavePending;
        }
        let wake = if project.is_some() {
            attempted.clone()
        } else {
            let mut cursor = None;
            loop {
                let page = match self
                    .pending_host_wakes_due_page(now, cursor, super::MAX_DUE_WAKE_PAGE_SIZE)
                    .await
                {
                    Ok(page) => page,
                    Err(error) => return WakeRecoveryOutcome::ReadFailed(error),
                };
                if let Some(pending) = page.wakes.into_iter().find(|wake| wake.id == attempted.id) {
                    if pending.revision != attempted.revision {
                        return WakeRecoveryOutcome::Unchanged;
                    }
                    break pending;
                }
                let Some(next) = page.next_cursor else {
                    return WakeRecoveryOutcome::Unchanged;
                };
                if cursor == Some(next) {
                    return WakeRecoveryOutcome::CursorStalled;
                }
                cursor = Some(next);
            }
        };
        match self
            .defer_wake_failure(wake, WakeFailure::Transient, now)
            .await
        {
            Ok(decision) => WakeRecoveryOutcome::Deferred(decision),
            Err(error) => WakeRecoveryOutcome::PersistFailed(error),
        }
    }

    /// Returns bounded durable wake history, including delivered and stopped wake intents.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if history cannot be loaded within the limit.
    pub async fn wake_history(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.wake_history(project, limit))
            .await
    }
}
