//! Runtime admission, cancellation, and shutdown lifecycle.

use super::{
    ProjectId, ProvisionalOutput, RunId, RunState, Runtime, RuntimeError, SeatId,
    ToolActivitySubscription, close_mcp_sessions,
};

use std::sync::{PoisonError, atomic::Ordering};
use tokio_util::task::task_tracker::TaskTrackerToken;

/// Shutdown behavior for active provider streams.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownMode {
    /// Quit: cancel every active run, which ends Interrupted, wait for accepted work to end, and
    /// leave waiting messages saved for the next launch.
    CancelActive,
    /// Stop accepting new commands and wait for accepted work to finish before returning.
    Drain,
}

impl Runtime {
    /// Whether Hull still has work to finish: a background command, a turn, a message being
    /// delivered, or a saved result or answer whose turn has not been admitted yet. Anything
    /// that exits, restarts or sleeps once Hull is done asks only this.
    #[must_use]
    pub fn has_outstanding_work(&self) -> bool {
        // In the order work moves: a command, its saved result, then the turn that reads it.
        if self
            .inner
            .shell_tasks
            .outstanding_run(|_, _| true)
            .is_some()
        {
            return true;
        }
        // Held across the signal, so no turn can start or end between the two reads.
        let Ok(active) = self.inner.active.lock() else {
            return true;
        };
        !active.is_empty()
            || self.inner.routine_scheduler_changed.owes_reply()
            || self
                .inner
                .seat_deliveries
                .lock()
                .map_or(true, |deliveries| !deliveries.is_empty())
            || self
                .inner
                .queued_seat_messages
                .lock()
                .map_or(true, |queues| {
                    queues.values().any(|queue| !queue.messages.is_empty())
                })
    }

    /// The originating run of a background command still stoppable in this project.
    #[must_use]
    pub(crate) fn background_run(&self, project: ProjectId, seat: Option<SeatId>) -> Option<RunId> {
        self.inner.shell_tasks.outstanding_run(|scope, owner| {
            scope == Some(project) && seat.is_none_or(|id| id == owner)
        })
    }

    /// The distinct seats working on a turn or background command, each with its project (`None` for Hull chat).
    #[must_use]
    pub fn working_seats(&self) -> Vec<(Option<ProjectId>, SeatId)> {
        let active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut seats: Vec<_> = active
            .values()
            .map(|run| (run.project, run.owner))
            .collect();
        drop(active);
        seats.extend(self.inner.shell_tasks.outstanding_seats());
        seats.sort_unstable();
        seats.dedup();
        seats
    }

    /// Returns the in-progress response for an active run, if one has started.
    #[must_use]
    pub fn live_response(&self, run: RunId) -> Option<ProvisionalOutput> {
        let active = self.inner.active.lock().ok()?.get(&run).cloned()?;
        active.live_response.lock().ok()?.clone()
    }

    /// The seat's latest usage reading and the run that reported it, kept in memory after the
    /// run ends until the seat's next reading.
    #[must_use]
    pub fn context_usage(&self, seat: SeatId) -> Option<(RunId, crate::ContextUsageState)> {
        self.inner
            .context_usage
            .lock()
            .ok()
            .and_then(|readings| readings.get(&seat).cloned())
    }

    pub(crate) fn invalidate_context_usage(&self, seat: SeatId) {
        if let Ok(mut readings) = self.inner.context_usage.lock() {
            readings.remove(&seat);
        }
    }

    /// Whether a reading from `route_id` and `model` belongs to the seat's selected model, the
    /// only model whose context the meter shows. A run still on the model the seat left, or on
    /// another route, reports no reading.
    pub(crate) async fn reads_selected_model(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        route_id: &str,
        model: &str,
    ) -> Result<bool, RuntimeError> {
        Ok(matches!(
            self.seat_model_selection(project, seat).await?.current_route,
            crate::SeatModelRouteStatus::Configured { route_id: selected, model: selected_model, .. }
                if selected.as_str() == route_id && selected_model == model
        ))
    }

    /// Restores the latest trustworthy reading for the selected model after a restart.
    ///
    /// # Errors
    /// Returns an error if the stored reading or seat selection cannot be read.
    pub async fn restore_context_usage(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<(RunId, crate::ContextUsageState)>, RuntimeError> {
        if let Some(reading) = self.context_usage(seat) {
            return Ok(Some(reading));
        }
        let Some(reading) = self
            .store_call(move |store| store.latest_context_reading(seat))
            .await?
        else {
            return Ok(None);
        };
        if !self
            .reads_selected_model(project, seat, &reading.route_id, &reading.model)
            .await?
        {
            return Ok(None);
        }
        let registry = self.route_registry_snapshot()?;
        let route = registry
            .routes
            .get(&hull_providers::RouteId::from(reading.route_id.as_str()))
            .ok_or(RuntimeError::UnknownRoute)?;
        let provider = registry
            .providers
            .get(&route.provider)
            .ok_or(RuntimeError::UnknownRoute)?;
        let configured_output = crate::generation_setup::request_settings(
            &registry,
            &route.id,
            &crate::ProviderRequestDefaults::default(),
        )
        .max_output_tokens;
        let limits = self
            .compaction_limits(route, &*provider.adapter, configured_output)
            .await;
        let reading = (
            reading.run,
            crate::ContextUsageState::Reported(std::sync::Arc::new(crate::ContextUsageSnapshot {
                route: route.id.clone(),
                model: reading.model,
                tokens: reading.tokens,
                request_output: limits.request_output,
                context_window_tokens: limits.known.then_some(limits.context_window),
            })),
        );
        let mut readings = self
            .inner
            .context_usage
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        Ok(Some(readings.entry(seat).or_insert(reading).clone()))
    }

    /// Watches an active run's live response. Read `live_response` after subscribing and on each
    /// change; changes coalesce, so a slow reader never holds up the provider. The value counts
    /// the replies the run has saved.
    ///
    /// # Errors
    /// Returns an error if the run is no longer active.
    pub fn observe_live_response(
        &self,
        run: RunId,
    ) -> Result<tokio::sync::watch::Receiver<u64>, RuntimeError> {
        Ok(self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .ok_or(RuntimeError::RunNotActive)?
            .response_changed
            .subscribe())
    }

    /// Prepares an authoritative, redacted activity watch before a generation is submitted.
    ///
    /// The subscription begins Pending. It reports Active only while an authorized tool
    /// invocation is awaited, keeps its selected-route attempt current, and
    /// reaches Finished when the run generation exits. Dropping the subscription unregisters
    /// it. A duplicate live subscription for the same run is rejected.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ToolActivityAlreadyObserved`] if this run already has an activity observer.
    pub fn prepare_tool_activity(
        &self,
        run: RunId,
    ) -> Result<ToolActivitySubscription, RuntimeError> {
        self.inner
            .tool_activity
            .prepare(run)
            .ok_or(RuntimeError::ToolActivityAlreadyObserved)
    }

    /// Stops new work, cancels or drains active generations, waits for admitted blocking work,
    /// then closes Runtime-owned MCP sessions and releases Store.
    ///
    /// # Errors
    /// Returns an error if shutdown bookkeeping or MCP closure fails.
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<(), RuntimeError> {
        // Admission closes under the same lock that hands out operation tokens, so no token can
        // appear once the tracker is closed and shutdown starts waiting on it.
        self.inner
            .shell_tasks
            .quit_save_failed
            .store(false, Ordering::Release);
        *self
            .inner
            .shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(mode);
        self.stop_routine_scheduler().await?;
        self.inner.operations.close();
        let finished = self.inner.operations.wait();
        tokio::pin!(finished);
        loop {
            let registered = self.inner.run_registered.notified();
            tokio::pin!(registered);
            registered.as_mut().enable();
            if mode == ShutdownMode::CancelActive {
                let active = self
                    .inner
                    .active
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .iter()
                    .map(|(id, run)| (*id, run.clone()))
                    .collect::<Vec<_>>();
                for (_, run) in &active {
                    // A turn the user already stopped stays Stopped.
                    if !run.cancellation.is_cancelled() {
                        run.quit.store(true, Ordering::Release);
                    }
                    run.cancellation.cancel();
                }
                for (id, run) in &active {
                    run.done.cancelled().await;
                    let id = *id;
                    let project = run.project;
                    let record = self
                        .store_call(move |store| store.run_record(project, id))
                        .await?;
                    if record.is_some_and(|record| record.state == RunState::Running) {
                        self.inner.store_workers.wait().await;
                        return Err(RuntimeError::StoreWorkerFailed);
                    }
                }
            }
            // Operations and detached turns all hold tracker tokens, so this ends only when every
            // admitted operation and turn is done; a run registered late wakes another pass.
            tokio::select! {
                () = &mut finished => break,
                () = &mut registered => {}
            }
        }
        self.stop_pending_summaries().await;
        self.flush_shell_completion_persistence().await?;
        self.inner.shell_tasks.shutdown().await;
        self.flush_shell_completion_persistence().await?;
        let store = self
            .inner
            .store
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take();
        self.inner.store_workers.wait().await;
        self.close_host_mcp_sessions().await?;
        drop(store);
        Ok(())
    }

    async fn close_host_mcp_sessions(&self) -> Result<(), RuntimeError> {
        self.stop_connecting_host_mcp().await;
        let mut sessions = self.inner.mcp_sessions.clone();
        if let Ok(host_mcp) = self.inner.host_mcp.read() {
            sessions.extend(host_mcp.sessions.iter().cloned());
            sessions.extend(host_mcp.retired.iter().cloned());
        }
        close_mcp_sessions(&sessions)
            .await
            .map_err(|_| RuntimeError::McpShutdown)
    }

    /// Cancels an active run and waits for durable finalization and process cleanup.
    ///
    /// # Errors
    /// Returns an error if the run is not active or cancellation cannot be persisted.
    pub async fn cancel(&self, run: RunId) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .ok_or(RuntimeError::RunNotActive)?;
        active.cancellation.cancel();
        active.done.cancelled().await;
        self.inner.store_workers.wait().await;
        let project = active.project;
        let record = self
            .store_call(move |store| store.run_record(project, run))
            .await?;
        match record.map(|record| record.state) {
            Some(RunState::Cancelled) | None => Ok(()),
            Some(RunState::Running) => Err(RuntimeError::StoreWorkerFailed),
            Some(_) => Err(RuntimeError::RunNotActive),
        }
    }

    /// Follows a request through delegated replies, returning its own turns in order.
    ///
    /// # Errors
    /// Returns an error if a teammate stops or needs user input, observation fails, or
    /// the caller cancels. Cancellation never stops another task on the same seat.
    pub async fn wait_for_task_reply(
        &self,
        project: ProjectId,
        run: RunId,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<RunId>, RuntimeError> {
        use hull_store::TaskReplies;
        use tokio::sync::broadcast::error::RecvError;
        let mut changes = self.subscribe_changes();
        loop {
            let replies = self
                .store_call(move |store| store.task_replies(project, run))
                .await?;
            let (active, pending) = match replies {
                TaskReplies::Finished(runs) => return Ok(runs),
                TaskReplies::Stopped => return Err(RuntimeError::DelegationStopped),
                TaskReplies::Question => return Err(RuntimeError::DelegationQuestion),
                TaskReplies::Waiting { active, pending } => (active, pending),
            };
            if cancellation.is_cancelled() {
                for run in active {
                    self.cancel_seat_message(run).await?;
                }
                return Err(crate::ProviderError::Cancelled.into());
            }
            for (scope, seat) in pending {
                if matches!(
                    self.seat_model_selection(scope, seat).await?.current_route,
                    crate::SeatModelRouteStatus::Unavailable { .. }
                ) {
                    return Err(RuntimeError::SeatModelRouteUnavailable);
                }
            }
            loop {
                tokio::select! {
                    () = cancellation.cancelled() => break,
                    () = self.inner.shutdown.cancelled() => return Err(RuntimeError::ShuttingDown),
                    change = changes.recv() => match change {
                        Ok(crate::RuntimeChange::Run(_) | crate::RuntimeChange::Data { .. })
                        | Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return Err(RuntimeError::ShuttingDown),
                        Ok(_) => {}
                    }
                }
            }
        }
    }

    /// Waits for the durable outcome of an externally admitted run using its activity watch.
    ///
    /// # Errors
    /// Returns an error if the run cannot be read or its activity watch closes before completion.
    pub async fn wait_for_observed_run(
        &self,
        admitted: crate::RunAdmitted,
        mut changed: tokio::sync::watch::Receiver<crate::ToolActivitySnapshot>,
    ) -> Result<RunState, RuntimeError> {
        loop {
            let record = self.run_record(admitted.project, admitted.run).await?;
            match record.map(|record| record.state) {
                Some(RunState::Running) => {}
                Some(state) => return Ok(state),
                None => return Err(RuntimeError::StoreWorkerFailed),
            }
            if changed.borrow_and_update().phase == crate::ToolActivityPhase::Finished {
                let record = self.run_record(admitted.project, admitted.run).await?;
                return match record.map(|record| record.state) {
                    Some(state) if state != RunState::Running => Ok(state),
                    _ => Err(RuntimeError::StoreWorkerFailed),
                };
            }
            changed
                .changed()
                .await
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        }
    }

    /// Whether active turns are being cancelled, so nothing that waits may start.
    pub(super) fn is_quitting(&self) -> bool {
        *self
            .inner
            .shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            == Some(ShutdownMode::CancelActive)
    }

    pub(super) fn begin_public_operation(&self) -> Result<TaskTrackerToken, RuntimeError> {
        let shutting_down = self
            .inner
            .shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if shutting_down.is_some() {
            return Err(RuntimeError::ShuttingDown);
        }
        Ok(self.inner.operations.token())
    }
}
