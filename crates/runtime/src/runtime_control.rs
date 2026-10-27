use super::lifecycle::{self, IdleBlockers, IdleDecision, IdlePolicy};
use super::{CommandReceipt, Runtime, RuntimeError, StartupSnapshot};
use hull_core::{
    AttemptState, CommandId, OwnerFence, ProjectId, RunState, SeatId, SourceRevision, Timestamp,
};
use hull_store::{
    HumanControlLease, LifecyclePreconditions, OwnerLease, SeatLifecycleState, StoreError,
    WakeState,
};
use std::collections::HashMap;

impl Runtime {
    /// Reads an unexpired human-control lease for display or policy calculation only.
    ///
    /// Dispatch authorization remains a transactional Store operation.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the lease cannot be read.
    pub async fn human_control_lease(
        &self,
        project: ProjectId,
        seat: SeatId,
        now: Timestamp,
    ) -> Result<Option<HumanControlLease>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.human_control_lease(project, seat, now))
            .await
    }

    /// Sets or revokes a human-control lease using Store's durable revision and command receipt.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the lease is invalid or its revision is stale.
    pub async fn set_human_control_lease(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        lease: Option<HumanControlLease>,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| {
                store.set_human_control_lease(
                    command_id,
                    project,
                    seat,
                    expected_revision,
                    lease,
                    &operation_ref,
                )
            })
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(receipt), Ok(())) => Ok(receipt),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Evaluates and persists one seat idle transition from a complete startup snapshot.
    ///
    /// Caller-supplied activity time must come from an authoritative Runtime activity observation.
    /// If no activity timestamp exists yet, the conservative result is Awake. The write uses the
    /// snapshot cursor, lifecycle revision, and human-control revision. Store rechecks current
    /// blockers in the same write transaction before persisting `Dormant`. When the decision is
    /// `Dormant`, the coordinator must stop owned work and then call `release_owner` with the same
    /// holder. These remain separate transactions, so a stale-fence failure requires reloading the
    /// startup snapshot before taking further action.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the snapshot is over limit, ownership is stale,
    /// or the lifecycle revision changed during evaluation.
    #[allow(
        clippy::too_many_arguments,
        reason = "All idle inputs are explicit so policy remains deterministic and restart-safe."
    )]
    pub async fn reconcile_seat_idle(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        fence: OwnerFence,
        source_revision: SourceRevision,
        now: Timestamp,
        last_activity_utc: Option<Timestamp>,
        policy: IdlePolicy,
        max_records: usize,
    ) -> Result<IdleDecision, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if fence.seat != seat {
            return Err(StoreError::WrongOwner.into());
        }
        self.store_call(move |store| store.validate_owner(fence, now))
            .await?;
        let snapshot = self
            .store_call(move |store| store.startup_snapshot(project, max_records))
            .await?;
        let existing = snapshot.seats.iter().find(|record| record.seat == seat);
        let activity = latest_activity(
            existing.map(|record| record.last_activity_utc),
            last_activity_utc,
        );
        let blockers = seat_idle_blockers(&snapshot, seat, now);
        let decision = lifecycle::decide_idle(now, policy, activity, blockers);
        let Some(activity) = activity else {
            return Ok(decision);
        };
        let state = match decision {
            IdleDecision::Awake => SeatLifecycleState::Awake,
            IdleDecision::IdlePending { .. } => SeatLifecycleState::IdlePending,
            IdleDecision::Dormant => SeatLifecycleState::Dormant,
        };
        let expected_revision = existing.map_or(0, |record| record.revision);
        let expected_control_revision = snapshot
            .human_control_leases
            .iter()
            .find(|record| record.seat == seat)
            .map_or(0, |record| record.control_revision);
        if existing.is_some_and(|record| {
            record.state == state
                && record.source_revision == source_revision
                && record.last_activity_utc == activity
        }) {
            return Ok(decision);
        }
        let preconditions = LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision,
            now,
        };
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| {
                store.set_seat_lifecycle_checked(
                    command_id,
                    project,
                    seat,
                    expected_revision,
                    state,
                    activity,
                    source_revision,
                    fence,
                    preconditions,
                    &operation_ref,
                )
            })
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(_), Ok(())) => {}
            (Err(error), _) | (_, Err(error)) => return Err(error),
        }
        Ok(decision)
    }

    /// Confirms that the current lease still matches an exact owner generation before resuming.
    ///
    /// Store's dispatch transactions independently check their fences and human-control gates,
    /// closing the check/use race. This method is an early, explicit resume guard only.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] when ownership expired or changed.
    pub async fn validate_owner(
        &self,
        fence: OwnerFence,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.validate_owner(fence, now))
            .await
    }

    /// Acquires the durable owner generation used to fence one seat coordinator.
    ///
    /// The caller must retain `holder` for matching renew/release operations and validate the
    /// returned fence after any sleep or process resume. Runtime dispatch transactions still
    /// validate their own fences, so this read-like check is not a substitute for Store gates.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when another live owner holds this seat.
    pub async fn acquire_owner(
        &self,
        project: ProjectId,
        seat: SeatId,
        holder: String,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, RuntimeError> {
        let _public_operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| store.acquire_owner(seat, &holder, expires_at, &operation_ref))
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(lease), Ok(())) => Ok(lease),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Renews a live owner generation without changing its fence.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if this coordinator no longer owns the seat.
    pub async fn renew_owner(
        &self,
        project: ProjectId,
        fence: OwnerFence,
        holder: String,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, RuntimeError> {
        let _public_operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| store.renew_owner(fence, &holder, expires_at, &operation_ref))
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(lease), Ok(())) => Ok(lease),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Releases a live owner generation after it has stopped dispatching work.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if this coordinator no longer owns the seat.
    pub async fn release_owner(
        &self,
        project: ProjectId,
        fence: OwnerFence,
        holder: String,
    ) -> Result<(), RuntimeError> {
        let _public_operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let operation_ref = operation.reference();
        let result = self
            .store_call(move |store| store.release_owner(fence, &holder, &operation_ref))
            .await;
        let completion = operation.complete_without_generation(self).await;
        result.and(completion)
    }
}

fn latest_activity(persisted: Option<Timestamp>, observed: Option<Timestamp>) -> Option<Timestamp> {
    match (persisted, observed) {
        (Some(persisted), Some(observed)) => {
            if persisted.as_utc() >= observed.as_utc() {
                Some(persisted)
            } else {
                Some(observed)
            }
        }
        (Some(timestamp), None) | (None, Some(timestamp)) => Some(timestamp),
        (None, None) => None,
    }
}

fn seat_idle_blockers(snapshot: &StartupSnapshot, seat: SeatId, now: Timestamp) -> IdleBlockers {
    let mut run_owners = HashMap::with_capacity(snapshot.runs.len());
    for record in &snapshot.runs {
        run_owners.insert(record.context.run, record.context.owner.seat);
    }

    let running_runs = snapshot
        .runs
        .iter()
        .filter(|record| record.context.owner.seat == seat && record.state == RunState::Running)
        .count();
    let running_attempts = snapshot
        .attempts
        .iter()
        .filter(|record| record.owner.seat == seat && record.state == AttemptState::Running)
        .count();
    let unsettled_effects = snapshot
        .unsettled_effects
        .iter()
        .filter(|effect| {
            run_owners
                .get(&effect.run)
                .is_none_or(|owner| *owner == seat)
        })
        .count();
    let pending_obligations = snapshot
        .obligations
        .iter()
        .filter(|item| item.owner == seat)
        .count();
    let human_control_lease = snapshot.human_control_leases.iter().any(|lease| {
        lease.seat == seat
            && !lease.revoked
            && lease
                .expires_at
                .is_some_and(|expires_at| expires_at.as_utc() > now.as_utc())
    });
    let eligible_wakes = snapshot
        .wakes
        .iter()
        .filter(|wake| {
            wake.target == seat
                && wake.state == WakeState::Pending
                && wake
                    .next_attempt_at
                    .is_none_or(|retry_at| retry_at.as_utc() <= now.as_utc())
        })
        .count();

    IdleBlockers {
        snapshot_complete: true,
        active_runs: running_runs.saturating_add(running_attempts),
        unsettled_effects,
        pending_obligations,
        human_control_lease,
        eligible_wakes,
    }
}
