use super::{Runtime, RuntimeError, StartupSnapshot};
use hull_core::{AttemptId, AttemptState, CommandId, ProjectId, RunId, RunState, SeatId};
use hull_store::StoreError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

impl Runtime {
    pub(super) async fn project_write_admission_gate(
        &self,
        project: ProjectId,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self.inner.project_write_admission_gates.lock().await;
            gates.retain(|_, gate| gate.strong_count() > 0);
            if let Some(gate) = gates.get(&project).and_then(std::sync::Weak::upgrade) {
                gate
            } else {
                let gate = Arc::new(tokio::sync::Mutex::new(()));
                gates.insert(project, Arc::downgrade(&gate));
                gate
            }
        };
        gate.lock_owned().await
    }

    /// Returns a coherent, bounded Store view used to reconcile Runtime state after startup.
    ///
    /// This is operational recovery data, not the Slice04 seat projection. An oversized request
    /// or project snapshot fails in full, with no partial records.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when the bounded recovery view is unavailable.
    pub async fn startup_snapshot(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<StartupSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.startup_snapshot(project, max_records))
            .await
    }

    /// Verifies that the bounded Store snapshot has no unresolved
    /// state before this Runtime attempts new provider dispatch. Generate calls this check
    /// automatically; supervisors may call it explicitly to surface Store recovery blockers early.
    ///
    /// Abandoned dispatched effects are durably settled as unknown before their runs are
    /// interrupted. They are never redispatched automatically. `max_records` bounds one
    /// reconciliation pass. If more effects remain, the pass reports their exact count and can be
    /// resumed by retrying this call for the same project.
    ///
    /// # Errors
    ///
    /// Returns a Store/worker error, a recovery-required error when durable state is unresolved,
    /// or [`RuntimeError::StartupReconciliationIncomplete`] when another bounded pass is needed.
    pub async fn reconcile_startup(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.reconcile_project_startup(project, max_records).await
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Startup recovery keeps the bounded snapshot and recovery gate ordering explicit."
    )]
    pub(super) async fn reconcile_project_startup(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<(), RuntimeError> {
        let _admission = self.project_write_admission_gate(project).await;
        let needs_recovery = self
            .store_call(move |store| store.project_has_recovery_blockers(project))
            .await?;
        if !needs_recovery {
            return Ok(());
        }

        let active_runs = {
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            active
                .iter()
                .filter(|(_, active)| active.project == project)
                .map(|(run, active)| (*run, (active.owner, active.attempt)))
                .collect::<HashMap<_, _>>()
        };

        let snapshot = self
            .store_call(move |store| store.startup_recovery_snapshot(project))
            .await?;
        let locally_active_runs = locally_active_running_runs(&snapshot, &active_runs);
        if !active_runs.is_empty() {
            if locally_active_runs.len() != active_runs.len() {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            // Do not settle effects or interrupt runs owned by this live Runtime. Only bypass
            // recovery when the snapshot's remaining blockers all belong to those exact runs.
            if has_recovery_blockers_outside_local_runs(&snapshot, &locally_active_runs) {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            return Ok(());
        }

        let snapshot = self
            .store_call(move |store| store.startup_recovery_snapshot(project))
            .await?;
        if snapshot.pending_project_mutation_snapshots {
            return Err(RuntimeError::StartupReconciliationRequired);
        }

        let effect_settlement = self
            .store_call(move |store| {
                store.settle_abandoned_effects_for_project(project, max_records)
            })
            .await;
        match effect_settlement {
            Ok(progress) if progress.remaining == 0 => {}
            Ok(progress) => {
                return Err(RuntimeError::StartupReconciliationIncomplete {
                    scanned: progress.scanned,
                    remaining: progress.remaining,
                });
            }
            Err(RuntimeError::Store(StoreError::LimitExceeded)) => {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            Err(error) => return Err(error),
        }

        let snapshot = self
            .store_call(move |store| store.startup_recovery_snapshot(project))
            .await?;
        if snapshot.pending_project_mutation_snapshots {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        let interrupted_runs = snapshot
            .runs
            .iter()
            .filter(|run| run.state == RunState::Running)
            .map(|run| run.context.run)
            .collect::<Vec<_>>();

        for run_id in interrupted_runs {
            let Some(run) = snapshot.runs.iter().find(|run| run.context.run == run_id) else {
                continue;
            };
            if snapshot.unsettled_effect_runs.contains(&run_id) {
                continue;
            }

            let owner = run.context.owner;

            for attempt in snapshot
                .attempts
                .iter()
                .filter(|attempt| attempt.run == run_id && attempt.state == AttemptState::Running)
            {
                let attempt_id = attempt.attempt;
                self.store_call(move |store| {
                    store.transition_attempt_during_recovery(
                        CommandId::new(),
                        project,
                        run_id,
                        attempt_id,
                        AttemptState::Interrupted,
                        owner,
                    )
                })
                .await?;
            }
            self.store_call(move |store| {
                store.transition_run_during_recovery(
                    CommandId::new(),
                    project,
                    run_id,
                    RunState::Interrupted,
                    owner,
                )
            })
            .await?;
        }

        let snapshot = self
            .store_call(move |store| store.startup_recovery_snapshot(project))
            .await?;
        let has_running_run = snapshot
            .runs
            .iter()
            .any(|run| matches!(run.state, RunState::Running | RunState::Uncertain));
        let has_running_attempt = snapshot
            .attempts
            .iter()
            .any(|attempt| attempt.state == AttemptState::Running);
        if has_running_run
            || has_running_attempt
            || !snapshot.unsettled_effect_runs.is_empty()
            || snapshot.pending_project_mutation_snapshots
        {
            return Err(RuntimeError::StartupReconciliationRequired);
        }

        Ok(())
    }
}

fn locally_active_running_runs(
    snapshot: &hull_store::StartupRecoverySnapshot,
    active_runs: &HashMap<RunId, (SeatId, Option<AttemptId>)>,
) -> HashSet<RunId> {
    active_runs
        .iter()
        .filter_map(|(run_id, (owner, attempt_id))| {
            let attempt_id = (*attempt_id)?;
            let run = snapshot
                .runs
                .iter()
                .find(|run| run.context.run == *run_id)?;
            let has_matching_running_attempt = snapshot.attempts.iter().any(|attempt| {
                attempt.run == *run_id
                    && attempt.attempt == attempt_id
                    && attempt.state == AttemptState::Running
            });
            (run.state == RunState::Running
                && run.context.owner == *owner
                && has_matching_running_attempt)
                .then_some(*run_id)
        })
        .collect()
}

fn has_recovery_blockers_outside_local_runs(
    snapshot: &hull_store::StartupRecoverySnapshot,
    locally_active_runs: &HashSet<RunId>,
) -> bool {
    snapshot.pending_project_mutation_snapshots
        || snapshot.runs.iter().any(|run| {
            matches!(run.state, RunState::Running | RunState::Uncertain)
                && !locally_active_runs.contains(&run.context.run)
        })
        || snapshot.attempts.iter().any(|attempt| {
            attempt.state == AttemptState::Running && !locally_active_runs.contains(&attempt.run)
        })
        || snapshot
            .unsettled_effect_runs
            .iter()
            .any(|run| !locally_active_runs.contains(run))
}
