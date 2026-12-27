use super::{
    DueWakePage, DueWakeProjectPage, ProjectId, ProviderEffort, RouteId, RunId, Runtime,
    RuntimeError, StoreError, Timestamp, WakeFailure, WakeId, WakeIntent, WakeState,
    WakeStopReason, wake_scan::decide_wake_retry, workflows,
};
use hull_core::TaskState;
use hull_core::{ContentBlock, Message, Role};
use tokio_util::task::task_tracker::TaskTrackerToken;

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
    let shown = Message::continuation(message.id(), context);
    let Some(display) = shown.display_text() else {
        return;
    };
    let mut restored = message.clone().with_display_text(display.to_owned());
    if let Some(label) = shown.sender_label() {
        restored = restored.with_sender_label(label.to_owned());
    }
    *message = restored;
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
            hull_core::WakeTarget::Project {
                project,
                task,
                seat,
            } => (project, task, seat),
            // Only routine runs are woken; everything else is a queued message.
            hull_core::WakeTarget::Host { .. } | hull_core::WakeTarget::ProjectChat { .. } => {
                return Err(RuntimeError::from_store(StoreError::Run(
                    hull_store::RunErrorKind::WakeNotEligible,
                )));
            }
        };
        let wake_id = input.wake.id;
        if let Some(reason) = self.wake_preflight(&input, Some(project), seat)? {
            return Ok(WakeDispatchExecution::Finished(
                WakeDispatchOutcome::Unavailable {
                    wake: wake_id,
                    reason,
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

        let snapshot = self
            .store_call(move |store| {
                store.work_snapshot(project, task, workflows::WORK_SNAPSHOT_LIMIT)
            })
            .await?;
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
        let scope = snapshot.scope;

        let run = RunId::new();
        let request = crate::generation_payload::GenerateInnerInput {
            run,
            work: Some((scope, task)),
            owner: seat,
            route_id: None,
            messages,
            max_output_tokens: input.max_output_tokens,
            effort: input.effort,
            wake_admission: Some((wake_id, None)),
            route_registry: Some(route_registry),
            persist_user_turn: false,
            pending_message: None,
            admission_receipt: None,
            submission_receipt: None,
        };
        self.generate_wake_dispatch(request, wake_id, wait_for_completion, operation)
            .await
    }

    async fn generate_wake_dispatch(
        &self,
        mut request: crate::generation_payload::GenerateInnerInput,
        wake: WakeId,
        wait_for_completion: bool,
        operation: TaskTrackerToken,
    ) -> Result<WakeDispatchExecution, RuntimeError> {
        if wait_for_completion {
            let _operation = operation;
            self.generate_operation(request).await?;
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

    fn wake_preflight(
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
    use hull_core::{DecisionResponsePayload, DecisionValue, MessageId};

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
            let message = Message::continuation(MessageId::new(), &context);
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
}
