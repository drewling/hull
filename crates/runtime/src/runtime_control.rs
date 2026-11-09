use super::lifecycle::{self, IdleBlockers, IdleDecision, IdlePolicy};
use super::{Runtime, RuntimeError};
use hull_core::{CommandId, ProjectId, SeatId, SourceRevision, Timestamp};
use hull_store::{LifecyclePreconditions, SeatLifecycleState};

impl Runtime {
    /// Evaluates and persists one seat idle transition from a complete seat-scoped projection.
    ///
    /// Caller-supplied activity time must come from an authoritative Runtime activity observation.
    /// If no activity timestamp exists yet, the conservative result is Awake. The write uses the
    /// snapshot cursor and lifecycle revision. Store rechecks current blockers in the same write
    /// transaction before persisting `Dormant`.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the active projection is over limit or the
    /// lifecycle revision changed during evaluation.
    #[allow(
        clippy::too_many_arguments,
        reason = "All idle inputs are explicit so policy remains deterministic and restart-safe."
    )]
    pub async fn reconcile_seat_idle(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        source_revision: SourceRevision,
        now: Timestamp,
        last_activity_utc: Option<Timestamp>,
        policy: IdlePolicy,
        max_records: usize,
    ) -> Result<IdleDecision, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let snapshot = self
            .store_call(move |store| store.seat_idle_snapshot(project, seat, now, max_records))
            .await?;
        let activity = latest_activity(
            snapshot
                .seat
                .as_ref()
                .map(|record| record.last_activity_utc),
            last_activity_utc,
        );
        let blockers = IdleBlockers {
            snapshot_complete: true,
            active_runs: snapshot
                .running_runs
                .saturating_add(snapshot.running_attempts),
            unsettled_effects: snapshot.unsettled_effects,
            pending_obligations: snapshot.pending_obligations,
            active_control_session: snapshot.active_control_session,
            eligible_wakes: snapshot.eligible_wakes,
        };
        let decision = lifecycle::decide_idle(now, policy, activity, blockers);
        let Some(activity) = activity else {
            return Ok(decision);
        };
        let state = match decision {
            IdleDecision::Awake => SeatLifecycleState::Awake,
            IdleDecision::IdlePending { .. } => SeatLifecycleState::IdlePending,
            IdleDecision::Dormant => SeatLifecycleState::Dormant,
        };
        let expected_revision = snapshot.seat.as_ref().map_or(0, |record| record.revision);
        if snapshot.seat.as_ref().is_some_and(|record| {
            record.state == state
                && record.source_revision == source_revision
                && record.last_activity_utc == activity
        }) {
            return Ok(decision);
        }
        let preconditions = LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            now,
        };
        self.store_call(move |store| {
            store.set_seat_lifecycle_checked(
                command_id,
                project,
                seat,
                expected_revision,
                state,
                activity,
                source_revision,
                preconditions,
            )
        })
        .await?;
        Ok(decision)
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
