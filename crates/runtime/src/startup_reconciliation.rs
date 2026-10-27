use super::{OWNER_LEASE_SECONDS, Runtime, RuntimeError, StartupSnapshot, ToolBackend};
use hull_core::{AttemptState, CommandId, ProjectId, RunState, Timestamp};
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

    /// Reconciles staged writes and verifies that no prior run/effect remains unsafe before
    /// allowing new provider dispatch for this project. Generate calls this gate automatically;
    /// supervisors may call it explicitly during startup to surface recovery blockers early.
    ///
    /// Pending or uncertain non-file effects are never replayed automatically. If Store state
    /// cannot be reconciled safely, this returns [`RuntimeError::StartupReconciliationRequired`]
    /// and keeps the project dispatch gate closed for this Runtime instance.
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
        let mut reconciled = self.inner.startup_reconciled.lock().await;
        if reconciled.contains(&project) {
            return Ok(());
        }

        let snapshot = self
            .store_call(move |store| {
                store.startup_recovery_snapshot(project, max_records, max_records)
            })
            .await?;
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

            // This Runtime's Store-open lock excludes a separately opened Store, but Store::clone
            // can still let another Runtime share the connection. The per-Runtime recovery lock
            // does not establish that a persisted worker in that other Runtime is no longer live.
            // This bounded snapshot does not close that separate concurrency gap.
            let owner_seat = run.context.owner.seat;
            let (fence, holder) = if let Some(owner) = snapshot
                .owners
                .iter()
                .find(|owner| owner.fence.seat == owner_seat && owner.expires_at.as_utc() > now)
            {
                let owns_running_attempt = snapshot.attempts.iter().any(|attempt| {
                    attempt.run == run_id
                        && attempt.state == AttemptState::Running
                        && attempt.owner == owner.fence
                });
                if !owns_running_attempt {
                    return Err(RuntimeError::StartupReconciliationRequired);
                }
                (owner.fence, format!("hull-runtime:{run_id}"))
            } else {
                let expires_at =
                    Timestamp::from_utc(now + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
                let holder = format!("hull-runtime:interrupted-recovery:{run_id}");
                let lease = self
                    .store_call({
                        let holder = holder.clone();
                        move |store| store.acquire_owner(owner_seat, &holder, expires_at)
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
                    store.transition_attempt(
                        CommandId::new(),
                        run_id,
                        attempt_id,
                        AttemptState::Interrupted,
                        fence,
                    )
                })
                .await?;
            }
            self.store_call(move |store| {
                store.transition_run(CommandId::new(), run_id, RunState::Interrupted, fence)?;
                store.release_owner(fence, &holder)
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
        if has_running_run || has_running_attempt || !snapshot.unsettled_effect_runs.is_empty() {
            return Err(RuntimeError::StartupReconciliationRequired);
        }

        reconciled.insert(project);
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
