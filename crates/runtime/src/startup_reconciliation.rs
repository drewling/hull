use super::{OWNER_LEASE_SECONDS, Runtime, RuntimeError, StartupSnapshot, ToolBackend};
use hull_core::{AttemptState, CommandId, ProjectId, RunState, Timestamp};
use hull_store::{RecoveryStart, StoreError};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

const RECOVERY_ADMISSION_WAIT_LIMIT: Duration = Duration::from_secs(60);
const RECOVERY_ADMISSION_RETRY_INITIAL: Duration = Duration::from_millis(10);
const RECOVERY_ADMISSION_RETRY_MAX: Duration = Duration::from_millis(250);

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
    /// Pending or uncertain non-file effects are never replayed automatically. If Store state
    /// cannot be reconciled safely, this returns [`RuntimeError::StartupReconciliationRequired`]
    /// and keeps the shared `StoreInner` admission gate closed. This process-local gate coordinates
    /// only Runtime instances sharing that `StoreInner`. It does not fence independently opened
    /// Store handles or other processes, and cannot prove quiescence of external descendants that
    /// outlive Runtime shutdown or a process crash.
    ///
    /// When another reconciliation owns recovery for the same Store coordinator, this waits up to 60
    /// seconds for that lease to finish. The wait is cancellation-aware and does not cancel the
    /// recovery owner. If contention remains, this returns [`StoreError::RecoveryInProgress`] so
    /// the caller can report the active recovery or retry.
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

    pub(super) async fn begin_project_recovery_with_wait_limit(
        &self,
        project: ProjectId,
        wait_limit: Duration,
    ) -> Result<RecoveryStart, RuntimeError> {
        let first_attempt = self
            .store_call(move |store| store.begin_project_recovery(project))
            .await;
        match first_attempt {
            Ok(recovery) => Ok(recovery),
            Err(RuntimeError::Store(StoreError::RecoveryInProgress)) => {
                let deadline = tokio::time::Instant::now() + wait_limit;
                let mut retry_delay = RECOVERY_ADMISSION_RETRY_INITIAL;
                loop {
                    tokio::time::sleep_until(
                        deadline.min(tokio::time::Instant::now() + retry_delay),
                    )
                    .await;
                    let attempt =
                        self.store_call(move |store| store.begin_project_recovery(project));
                    match tokio::time::timeout_at(deadline, attempt).await {
                        Err(_) => return Err(StoreError::RecoveryInProgress.into()),
                        Ok(Ok(recovery)) => return Ok(recovery),
                        Ok(Err(RuntimeError::Store(StoreError::RecoveryInProgress))) => {
                            retry_delay = retry_delay
                                .saturating_mul(2)
                                .min(RECOVERY_ADMISSION_RETRY_MAX);
                        }
                        Ok(Err(error)) => return Err(error),
                    }
                }
            }
            Err(error) => Err(error),
        }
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
        let recovery = self
            .begin_project_recovery_with_wait_limit(project, RECOVERY_ADMISSION_WAIT_LIMIT)
            .await?;
        let recovery = match recovery {
            RecoveryStart::AlreadyReady => return Ok(()),
            RecoveryStart::Lease(recovery) => recovery,
        };
        let recovery_ref = recovery.as_ref();

        // Refuse filesystem reconciliation while a durable live owner may still be writing.
        let preflight = self
            .store_call(move |store| {
                store.startup_recovery_snapshot(project, max_records, max_records)
            })
            .await?;
        ensure_no_live_owner_for_running_runs(&preflight, chrono::Utc::now())?;

        let recovery_ref_for_journals = recovery_ref.clone();
        let patch_batches = self
            .store_call(move |store| {
                store.load_patch_recovery_batches(project, &recovery_ref_for_journals)
            })
            .await?;
        if !patch_batches.is_empty() {
            let Some(root) = self.project_write_root(project)? else {
                return Err(RuntimeError::StartupReconciliationRequired);
            };
            for batch in patch_batches {
                let batch_for_commit = batch.clone();
                let recovery_ref_for_files = recovery_ref.clone();
                let recovery_use = self
                    .store_call(move |store| recovery_ref_for_files.enter(&store, project))
                    .await?;
                let installed = crate::project_apply_patch::reconcile_prepared_patch_batch(
                    root.clone(),
                    batch,
                    Some(recovery_use),
                )
                .await
                .map_err(|_| RuntimeError::StartupReconciliationRequired)?;
                let recovery_ref_for_batch = recovery_ref.clone();
                if installed {
                    self.store_call(move |store| {
                        store.commit_recovered_patch_batch(
                            &batch_for_commit,
                            &recovery_ref_for_batch,
                        )
                    })
                    .await?;
                } else {
                    self.store_call(move |store| {
                        store.settle_recovered_patch_batch(
                            &batch_for_commit,
                            &recovery_ref_for_batch,
                        )
                    })
                    .await?;
                }
            }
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
            let recovery_ref = recovery_ref.clone();
            self.store_call(move |store| {
                store.reconcile_staged_writes_for_project(root, project, max_records, &recovery_ref)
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

            // The gate coordinates Runtime instances only when they share this StoreInner. It does
            // not exclude independently opened Stores or prove that a persisted external worker in
            // another process is no longer live. Those remain separate recovery limitations.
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
                let recovery_ref = recovery_ref.clone();
                let lease = self
                    .store_call({
                        let holder = holder.clone();
                        move |store| {
                            store.acquire_owner_during_recovery(
                                project,
                                owner_seat,
                                &holder,
                                expires_at,
                                &recovery_ref,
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
                let recovery_ref = recovery_ref.clone();
                self.store_call(move |store| {
                    store.transition_attempt_during_recovery(
                        CommandId::new(),
                        project,
                        run_id,
                        attempt_id,
                        AttemptState::Interrupted,
                        fence,
                        &recovery_ref,
                    )
                })
                .await?;
            }
            let recovery_ref = recovery_ref.clone();
            self.store_call(move |store| {
                store.transition_run_during_recovery(
                    CommandId::new(),
                    project,
                    run_id,
                    RunState::Interrupted,
                    fence,
                    &recovery_ref,
                )?;
                store.release_owner_during_recovery(project, fence, &holder, &recovery_ref)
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

        self.store_call(move |store| recovery.finish(&store))
            .await?;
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
                }
                | ToolBackend::ProjectApplyPatch {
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
