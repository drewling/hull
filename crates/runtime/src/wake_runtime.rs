use super::{
    AttemptId, Capability, CommandId, CommitReceipt, DueWakePage, ProjectId, ProviderEffort,
    RouteId, RunId, Runtime, RuntimeError, SourceRevision, Timestamp, ToolDispatchMode,
    WakeBackoffPolicy, WakeClaim, WakeFailure, WakeId, WakeIntent, WakeRetryDecision, WakeState,
    WakeStopReason, lifecycle, workflows,
};

/// Trusted host configuration and durable wake identity for one automatic work dispatch.
#[derive(Clone, Debug)]
pub struct WakeDispatchInput {
    pub project: ProjectId,
    pub wake: WakeIntent,
    pub claim_command_id: CommandId,
    pub generate_command_id: CommandId,
    pub holder: String,
    pub now: Timestamp,
    pub expires_at: Timestamp,
    pub route: RouteId,
    pub route_source: SourceRevision,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

/// Why a wake cannot currently be dispatched without changing durable wake state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeUnavailableReason {
    ExecutorUnavailable,
    MissingWorkInput,
    InvalidWorkInput,
    RouteUnavailable,
}

/// Result of checking and dispatching one pending wake.
#[derive(Clone, Debug)]
pub enum WakeDispatchOutcome {
    Dispatched {
        wake: WakeId,
        receipt: CommitReceipt,
    },
    Unavailable {
        wake: WakeId,
        reason: WakeUnavailableReason,
    },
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

    /// Verifies a task's authored execution input before claiming its wake, then dispatches it
    /// through the normal Generate machinery under the `WakeClaim`'s existing owner fence.
    ///
    /// # Errors
    /// Returns an error if a Store or Runtime operation fails after preflight, including when the
    /// wake claim becomes stale or the run cannot be admitted.
    #[allow(clippy::too_many_lines)]
    pub async fn dispatch_wake(
        &self,
        input: WakeDispatchInput,
    ) -> Result<WakeDispatchOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let wake_id = input.wake.id;
        if input.project != input.wake.project || input.wake.state != WakeState::Pending {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::ExecutorUnavailable,
            });
        }

        let route_registry = self.route_registry_snapshot()?;
        if !self.wake_route_ready(
            &route_registry,
            input.project,
            &input.route,
            &input.route_source,
        ) {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::RouteUnavailable,
            });
        }

        let project = input.project;
        let task = input.wake.task;
        let snapshot = self
            .store_call(move |store| {
                store.work_snapshot(project, task, workflows::WORK_SNAPSHOT_LIMIT)
            })
            .await?;
        if snapshot.task != task || snapshot.scope.project() != project {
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
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = pin.artifact.clone();
        let messages = match self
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

        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let claim_result = self
            .store_call({
                let input = input.clone();
                let operation = operation_ref.clone();
                move |store| {
                    store.claim_wake(
                        input.claim_command_id,
                        input.project,
                        wake_id,
                        &input.holder,
                        input.now,
                        input.expires_at,
                        &operation,
                    )
                }
            })
            .await;
        let claim = match claim_result {
            Ok(claim) => claim,
            Err(error) => {
                let _ = operation.complete_without_generation(self).await;
                return Err(error);
            }
        };
        #[cfg(test)]
        if let Ok(mut hook) = self.inner.wake_after_claim_hook.lock()
            && let Some(hook) = hook.take()
        {
            hook();
        }
        let wake_admission = hull_store::WakeGenerateAdmission {
            wake: wake_id,
            wake_revision: input.wake.revision,
            input_revision: pin.revision,
            input: pin.artifact,
            fence: claim.lease.fence,
            holder: input.holder,
        };
        let receipt = self
            .generate(
                input.generate_command_id,
                RunId::new(),
                AttemptId::new(),
                task,
                snapshot.scope,
                input.wake.target,
                input.route,
                input.route_source,
                messages,
                input.max_output_tokens,
                input.effort,
                false,
                None,
                None,
                Some(wake_admission),
                ToolDispatchMode::Enabled,
                None,
                Some(operation),
                Some(route_registry),
            )
            .await?;
        Ok(WakeDispatchOutcome::Dispatched {
            wake: wake_id,
            receipt,
        })
    }

    fn wake_route_ready(
        &self,
        registry: &super::RouteRegistry,
        project: ProjectId,
        route_id: &RouteId,
        route_source: &hull_core::SourceRevision,
    ) -> bool {
        if registry
            .host_settings
            .as_ref()
            .is_some_and(|settings| settings.route_source.as_ref() != Some(route_source))
        {
            return false;
        }
        let Some(route) = registry.routes.get(route_id).cloned() else {
            return false;
        };
        let Some(provider) = registry.providers.get(&route.provider).cloned() else {
            return false;
        };
        let route_supports_tools = route.available_capabilities.contains(Capability::ToolCalls);
        let has_project_context_tools =
            self.inner
                .project_host_contexts
                .read()
                .is_ok_and(|contexts| {
                    contexts
                        .get(&project)
                        .is_some_and(|context| !context.tools.is_empty())
                });
        let has_tools = route_supports_tools
            && (has_project_context_tools
                || self.inner.tools.keys().any(|(tool_project, _)| {
                    tool_project.is_none() || *tool_project == Some(project)
                }));
        let adapter_capabilities = provider.adapter.capabilities(&route);
        let tools_required = route.required_capabilities.contains(Capability::ToolCalls);
        let adapter_supports_tools = adapter_capabilities.contains(Capability::ToolCalls);
        route
            .available_capabilities
            .supports(&route.required_capabilities)
            && route.available_capabilities.contains(Capability::Streaming)
            && (!tools_required || has_tools)
            && adapter_capabilities.supports(&route.required_capabilities)
            && adapter_capabilities.contains(Capability::Streaming)
            && (!has_tools || adapter_supports_tools)
    }

    /// Claims a due wake and acquires its target seat generation atomically in Store.
    ///
    /// Human-control and owner-expiry checks are performed transactionally by Store. A separate
    /// informational lease read must never be used to authorize dispatch.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the wake is not due, already claimed, or gated.
    pub async fn claim_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        holder: String,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<WakeClaim, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| {
                store.claim_wake(
                    command_id,
                    project,
                    wake,
                    &holder,
                    now,
                    expires_at,
                    &operation_ref,
                )
            })
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(claim), Ok(())) => Ok(claim),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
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
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| store.mark_wake_delivered(wake, &operation_ref))
            .await;
        let completion = operation.complete_without_generation(self).await;
        result.and(completion)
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
        command_id: CommandId,
        wake: WakeIntent,
        failure: WakeFailure,
        now: Timestamp,
        policy: WakeBackoffPolicy,
    ) -> Result<WakeRetryDecision, RuntimeError> {
        let retryable = !matches!(failure, WakeFailure::Cancelled);
        let decision =
            lifecycle::decide_wake_retry(now, wake.attempts.saturating_add(1), retryable, policy);
        let _operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(wake.project).await?;
        let operation_ref = operation.reference();
        let persistence = match decision {
            WakeRetryDecision::RetryAt(next_attempt_at) => {
                self.store_call(move |store| {
                    store.defer_wake(
                        command_id,
                        wake.project,
                        wake.id,
                        wake.revision,
                        next_attempt_at,
                        failure,
                        &operation_ref,
                    )
                })
                .await
            }
            WakeRetryDecision::Stop => {
                let operation_ref = operation.reference();
                self.store_call(move |store| {
                    store.stop_wake(
                        command_id,
                        wake.project,
                        wake.id,
                        wake.revision,
                        WakeStopReason::AttemptsExhausted,
                        &operation_ref,
                    )
                })
                .await
            }
        };
        let completion = operation.complete_without_generation(self).await;
        persistence?;
        completion?;
        Ok(decision)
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
