use super::{OWNER_LEASE_SECONDS, Runtime, RuntimeError, StartupSnapshot, ToolBackend};
use hull_core::{
    AttemptId, AttemptState, CommandId, OwnerFence, ProjectId, RunId, RunState, Timestamp,
};
use hull_store::StoreError;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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
                .map(|(run, active)| (*run, (active.fence, active.attempt)))
                .collect::<HashMap<_, _>>()
        };

        let snapshot = self
            .store_call(move |store| store.startup_recovery_snapshot(project, max_records))
            .await?;
        let locally_active_runs =
            locally_active_running_runs(&snapshot, &active_runs, chrono::Utc::now());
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

        let now = chrono::Utc::now();
        ensure_no_live_owner_for_running_runs(&snapshot, now)?;
        if !snapshot.staged_writes.is_empty() {
            let Some(root) = self.project_write_root(project)? else {
                return Err(RuntimeError::StartupReconciliationRequired);
            };
            self.store_call({
                let root = root.clone();
                move |store| {
                    store.reconcile_staged_write_batches_for_project(&root, project, max_records)
                }
            })
            .await?;
            self.store_call(move |store| {
                store.reconcile_staged_writes_for_project(root, project, max_records)
            })
            .await?;
        }

        let snapshot = self
            .store_call(move |store| store.startup_recovery_snapshot(project, max_records))
            .await?;
        let now = chrono::Utc::now();
        if !snapshot.staged_writes.is_empty() || snapshot.pending_project_mutation_snapshots {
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
            .store_call(move |store| store.startup_recovery_snapshot(project, max_records))
            .await?;
        if !snapshot.staged_writes.is_empty() || snapshot.pending_project_mutation_snapshots {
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
            let observed_owner = snapshot
                .owners
                .iter()
                .find(|owner| owner.fence.seat == owner_seat && owner.expires_at.as_utc() > now);
            if observed_owner.is_some_and(|owner| owner_holder_process_is_alive(&owner.holder)) {
                return Err(RuntimeError::StartupReconciliationRequired);
            }

            let (fence, holder) = if let Some(owner) = observed_owner {
                let holder = format!(
                    "hull-runtime:pid:{}:interrupted-recovery:{run_id}",
                    std::process::id()
                );
                let expected = hull_store::OwnerLease {
                    fence: owner.fence,
                    expires_at: owner.expires_at,
                };
                let lease = self
                    .store_call({
                        let previous_holder = owner.holder.clone();
                        let holder = holder.clone();
                        move |store| {
                            store.replace_owner_during_recovery(
                                project,
                                &expected,
                                &previous_holder,
                                &holder,
                                Timestamp::from_utc(
                                    now + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
                                ),
                            )
                        }
                    })
                    .await?;
                (lease.fence, holder)
            } else {
                let expires_at =
                    Timestamp::from_utc(now + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
                let holder = format!(
                    "hull-runtime:pid:{}:interrupted-recovery:{run_id}",
                    std::process::id()
                );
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
            .store_call(move |store| store.startup_recovery_snapshot(project, max_records))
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
        let mut roots = self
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
        if let Ok(contexts) = self.inner.project_host_contexts.read()
            && let Some(context) = contexts.get(&project)
        {
            roots.insert(context.root.clone());
        }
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
                owner.fence.seat == run.context.owner.seat
                    && owner.expires_at.as_utc() > now
                    && owner_holder_process_is_alive(&owner.holder)
            })
        });
    if has_live_owner {
        Err(RuntimeError::StartupReconciliationRequired)
    } else {
        Ok(())
    }
}

fn locally_active_running_runs(
    snapshot: &hull_store::StartupRecoverySnapshot,
    active_runs: &HashMap<RunId, (OwnerFence, Option<AttemptId>)>,
    now: chrono::DateTime<chrono::Utc>,
) -> HashSet<RunId> {
    active_runs
        .iter()
        .filter_map(|(run_id, (fence, attempt_id))| {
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
            let has_matching_live_owner = snapshot.owners.iter().any(|owner| {
                owner.fence == *fence
                    && owner.expires_at.as_utc() > now
                    && owner_holder_process_is_alive(&owner.holder)
            });
            (run.state == RunState::Running
                && run.context.owner == *fence
                && has_matching_running_attempt
                && has_matching_live_owner)
                .then_some(*run_id)
        })
        .collect()
}

fn owner_holder_process_is_alive(holder: &str) -> bool {
    let Some(pid_text) = holder
        .strip_prefix("hull-runtime:pid:")
        .and_then(|identity| identity.split_once(':').map(|(pid, _)| pid))
    else {
        return true;
    };
    let Ok(pid) = pid_text.parse::<libc::pid_t>() else {
        return true;
    };
    if pid <= 0 {
        return true;
    }

    #[cfg(unix)]
    {
        // SAFETY: Signal 0 checks process existence and does not deliver a signal.
        if unsafe { libc::kill(pid, 0) } == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn has_recovery_blockers_outside_local_runs(
    snapshot: &hull_store::StartupRecoverySnapshot,
    locally_active_runs: &HashSet<RunId>,
) -> bool {
    snapshot.pending_project_mutation_snapshots
        || !snapshot.staged_writes.is_empty()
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
