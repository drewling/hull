use super::{OWNER_LEASE_SECONDS, Runtime, RuntimeError, StartupSnapshot, ToolBackend};
use hull_core::{AttemptState, CommandId, ProjectId, RunState, Timestamp};
use hull_store::StoreError;
use std::collections::HashSet;
use std::path::PathBuf;

impl Runtime {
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

    /// Reconciles staged writes and verifies that the bounded Store snapshot has no unresolved
    /// state before this Runtime attempts new provider dispatch. Generate calls this check
    /// automatically; supervisors may call it explicitly to surface Store recovery blockers early.
    ///
    /// Abandoned dispatched effects are durably settled as unknown before their runs are
    /// interrupted. They are never redispatched automatically. If durable state cannot be
    /// reconciled safely, this returns [`RuntimeError::StartupReconciliationRequired`].
    ///
    /// # Errors
    ///
    /// Returns a Store/worker error, or a recovery-required error when durable state is unresolved.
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
        reason = "Startup recovery keeps snapshot, staged-write, and owner-fenced replay ordering explicit."
    )]
    pub(super) async fn reconcile_project_startup(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<(), RuntimeError> {
        let needs_recovery = self
            .store_call(move |store| store.project_has_recovery_blockers(project))
            .await?;
        if !needs_recovery {
            return Ok(());
        }

        let snapshot = self
            .store_call(move |store| {
                store.startup_recovery_snapshot(project, max_records, max_records)
            })
            .await?;
        if snapshot.pending_project_mutation_snapshots {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        let now = chrono::Utc::now();
        ensure_no_live_owner_for_running_runs(&snapshot, now)?;
        if !snapshot.staged_writes.is_empty() {
            let Some(root) = self.project_write_root(project)? else {
                return Err(RuntimeError::StartupReconciliationRequired);
            };
            self.store_call(move |store| {
                store.reconcile_staged_writes_for_project(root, project, max_records)
            })
            .await?;
        }

        let snapshot = self
            .store_call(move |store| {
                store.startup_recovery_snapshot(project, max_records, max_records)
            })
            .await?;
        let now = chrono::Utc::now();
        if snapshot.pending_project_mutation_snapshots {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        ensure_no_live_owner_for_running_runs(&snapshot, now)?;

        let effect_settlement = self
            .store_call(move |store| {
                store.settle_abandoned_effects_for_project(project, max_records)
            })
            .await;
        match effect_settlement {
            Ok(()) => {}
            Err(RuntimeError::Store(StoreError::LimitExceeded)) => {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            Err(error) => return Err(error),
        }

        let snapshot = self
            .store_call(move |store| {
                store.startup_recovery_snapshot(project, max_records, max_records)
            })
            .await?;
        if snapshot.pending_project_mutation_snapshots {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        ensure_no_live_owner_for_running_runs(&snapshot, chrono::Utc::now())?;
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

            let owner_seat = run.context.owner.seat;
            let (fence, holder) = if snapshot
                .owners
                .iter()
                .any(|owner| owner.fence.seat == owner_seat && owner.expires_at.as_utc() > now)
            {
                return Err(RuntimeError::StartupReconciliationRequired);
            } else {
                let expires_at =
                    Timestamp::from_utc(now + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
                let holder = format!("hull-runtime:interrupted-recovery:{run_id}");
                let lease = self
                    .store_call({
                        let holder = holder.clone();
                        move |store| {
                            store.acquire_owner_during_recovery(
                                project, owner_seat, &holder, expires_at,
                            )
                        }
                    })
                    .await?;
                (lease.fence, holder)
            };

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
                        fence,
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
                    fence,
                )?;
                store.release_owner_during_recovery(project, fence, &holder)
            })
            .await?;
        }

        let snapshot = self
            .store_call(move |store| {
                store.startup_recovery_snapshot(project, max_records, max_records)
            })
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
            || !snapshot.staged_writes.is_empty()
            || snapshot.pending_project_mutation_snapshots
        {
            return Err(RuntimeError::StartupReconciliationRequired);
        }

        Ok(())
    }

    fn project_write_root(&self, project: ProjectId) -> Result<Option<PathBuf>, RuntimeError> {
        let roots = self
            .inner
            .tools
            .values()
            .filter_map(|registration| match &registration.backend {
                ToolBackend::ProjectFileWrite {
                    project: tool_project,
                    root,
                } if *tool_project == project => Some(root.clone()),
                _ => None,
            })
            .collect::<HashSet<_>>();
        if roots.len() > 1 {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        Ok(roots.into_iter().next())
    }
}

fn ensure_no_live_owner_for_running_runs(
    snapshot: &hull_store::StartupRecoverySnapshot,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), RuntimeError> {
    let has_live_owner = snapshot
        .runs
        .iter()
        .filter(|run| matches!(run.state, RunState::Running | RunState::Uncertain))
        .any(|run| {
            snapshot.owners.iter().any(|owner| {
                owner.fence.seat == run.context.owner.seat && owner.expires_at.as_utc() > now
            })
        });
    if has_live_owner {
        Err(RuntimeError::StartupReconciliationRequired)
    } else {
        Ok(())
    }
}
