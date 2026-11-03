use super::{
    PoisonedStoreMutex, ProjectId, Store, StoreError, StoreInner, parse_attempt_state,
    parse_run_state,
};
use rusqlite::OptionalExtension;
use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};

fn project_has_recovery_blockers(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND state IN ('running','uncertain'))
             OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.state='running')
             OR EXISTS(SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown'))
             OR EXISTS(SELECT 1 FROM staged_writes WHERE project_id=?1 AND state='pending')
             OR EXISTS(SELECT 1 FROM project_mutation_snapshots s
                       JOIN project_mutation_rounds r ON r.id=s.round_id
                       WHERE r.project_id=?1 AND s.state='pending')",
            [project.to_string()],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

/// An owned operation admission for one project in one live Store coordinator.
///
/// Dropping an uncompleted permit closes admission for the project. A permit is process-local and
/// does not establish quiescence for work that survives the Store coordinator.
pub struct ProjectOperationPermit {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
    active: bool,
}

/// A non-owning reference used by individual Store calls under an operation permit.
///
/// Cloning this reference does not extend the operation lifetime. Each Store mutation must enter
/// it before doing work, and the resulting guard remains counted through that call.
#[derive(Clone)]
pub struct ProjectOperationRef {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
}

/// A counted use of an operation permit for one synchronous Store call.
pub struct ProjectOperationUse {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
    active: bool,
}

/// An independently counted child operation for Runtime-owned external work.
pub struct ProjectWorkerPermit {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
    active: bool,
}

/// A non-owning reference used by Store calls made by a child worker.
#[derive(Clone)]
pub struct ProjectWorkerRef {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
}

/// Result of attempting to acquire the exclusive recovery lease.
pub enum RecoveryStart {
    /// Another Runtime already completed recovery for this `StoreInner` and project.
    AlreadyReady,
    /// This caller owns the exclusive recovery lease.
    Lease(RecoveryLease),
}

/// Exclusive, retryable recovery ownership for one project in one Store coordinator.
pub struct RecoveryLease {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
    active: bool,
}

/// A non-owning reference used by individual recovery Store calls.
#[derive(Clone)]
pub struct RecoveryRef {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
}

/// A counted use of the recovery lease for one Store call.
pub struct RecoveryUse {
    inner: Arc<StoreInner>,
    project: ProjectId,
    token: u64,
    active: bool,
}

#[derive(Default)]
pub(crate) struct RecoveryGate {
    projects: HashMap<ProjectId, ProjectState>,
    next_token: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum AdmissionState {
    Closing,
    Ready,
}

struct ProjectState {
    admission: AdmissionState,
    operations: HashMap<u64, OperationState>,
    recovery: Option<RecoveryState>,
}

struct OperationState {
    parent: Option<u64>,
    children: usize,
    in_flight: usize,
    owner_live: bool,
    run: Option<hull_core::RunId>,
    generation: Option<(hull_core::RunId, hull_core::AttemptId)>,
}

struct RecoveryState {
    token: u64,
    in_flight: usize,
    owner_live: bool,
}

impl Default for ProjectState {
    fn default() -> Self {
        Self {
            admission: AdmissionState::Closing,
            operations: HashMap::new(),
            recovery: None,
        }
    }
}

impl Store {
    /// Runs a read or transition while observing the shared project's admission status.
    ///
    /// The callback receives `true` only when the project is Ready with no live operations or
    /// recovery owner. The gate remains locked through the callback so the observed status cannot
    /// race a new admission or recovery close.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] when the durable project is absent, a gate or
    /// database error, or the callback's error.
    pub(crate) fn with_project_gate_status<T>(
        &self,
        project: ProjectId,
        transition: impl FnOnce(bool) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let gate = self.lock_recovery_gate()?;
        let exists = self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !exists {
            return Err(StoreError::ProjectNotFound);
        }
        let safe = gate.projects.get(&project).is_some_and(|state| {
            state.admission == AdmissionState::Ready
                && state.recovery.is_none()
                && state.operations.is_empty()
        });
        transition(safe)
    }

    /// Acquires a project-scoped operation permit before any work-enabling mutation or external
    /// side effect begins.
    ///
    /// The permit must be explicitly completed after durable finalization. An incomplete drop
    /// fails closed by requiring startup recovery before later admissions.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] while recovery is closing or reconciling this
    /// project, or [`StoreError::Poisoned`] if the gate lock is poisoned.
    pub fn begin_project_operation(
        &self,
        project: ProjectId,
    ) -> Result<ProjectOperationPermit, StoreError> {
        let mut gate = self.lock_recovery_gate()?;
        let exists = self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !exists {
            return Err(StoreError::ProjectNotFound);
        }
        let token = gate.next_token()?;
        let state = gate.projects.entry(project).or_default();
        if state.admission == AdmissionState::Closing {
            return Err(StoreError::RecoveryRequired);
        }
        state.operations.insert(
            token,
            OperationState {
                parent: None,
                children: 0,
                in_flight: 0,
                owner_live: true,
                run: None,
                generation: None,
            },
        );
        Ok(ProjectOperationPermit {
            inner: Arc::clone(&self.inner),
            project,
            token,
            active: true,
        })
    }

    /// Closes new project admissions and acquires recovery ownership if no admitted operation is
    /// still live. A blocked or abandoned recovery remains closed and can be retried.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryBlocked`] when an operation is still live,
    /// [`StoreError::RecoveryInProgress`] when another recovery owns the project, or
    /// [`StoreError::Poisoned`] if the gate lock is poisoned.
    pub fn begin_project_recovery(&self, project: ProjectId) -> Result<RecoveryStart, StoreError> {
        let mut gate = self.lock_recovery_gate()?;
        let exists = self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !exists {
            return Err(StoreError::ProjectNotFound);
        }
        if gate
            .projects
            .get(&project)
            .is_some_and(|state| state.admission == AdmissionState::Ready)
        {
            // Recovery is also the normal Runtime "ensure ready" path. A healthy project may
            // have live operations, so only an abandoned permit or explicit shutdown can close
            // admission. Do not turn a concurrent request into an accidental recovery barrier.
            return Ok(RecoveryStart::AlreadyReady);
        }
        let token = gate.next_token()?;
        let state = gate.projects.entry(project).or_default();
        state.admission = AdmissionState::Closing;
        if state.recovery.is_some() {
            return Err(StoreError::RecoveryInProgress);
        }
        if !state.operations.is_empty() {
            return Err(StoreError::RecoveryBlocked);
        }
        state.recovery = Some(RecoveryState {
            token,
            in_flight: 0,
            owner_live: true,
        });
        Ok(RecoveryStart::Lease(RecoveryLease {
            inner: Arc::clone(&self.inner),
            project,
            token,
            active: true,
        }))
    }

    /// Runs a Store transition only while the shared project coordinator is ready and has no
    /// admitted operations or recovery owner.
    ///
    /// The gate remains locked while `transition` runs, preserving the gate-before-connection
    /// lock order and preventing a new operation or recovery from racing a quiescence-only
    /// transition such as granting human control.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] when the project is absent, [`StoreError::RecoveryRequired`]
    /// when it has not been reconciled, [`StoreError::RecoveryInProgress`] when recovery owns it,
    /// [`StoreError::RecoveryBlocked`] while any operation remains live, or the transition's
    /// original error.
    pub(crate) fn while_project_quiescent<T>(
        &self,
        project: ProjectId,
        transition: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let gate = self.lock_recovery_gate()?;
        let exists = self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !exists {
            return Err(StoreError::ProjectNotFound);
        }
        let Some(state) = gate.projects.get(&project) else {
            return Err(StoreError::RecoveryRequired);
        };
        if state.admission != AdmissionState::Ready {
            return Err(if state.recovery.is_some() {
                StoreError::RecoveryInProgress
            } else {
                StoreError::RecoveryRequired
            });
        }
        if state.recovery.is_some() {
            return Err(StoreError::RecoveryInProgress);
        }
        if !state.operations.is_empty() {
            return Err(StoreError::RecoveryBlocked);
        }
        transition()
    }

    /// Runs a non-custody status transition while project admission is Ready.
    ///
    /// Unlike `while_project_quiescent`, this permits live ordinary operations. The gate remains
    /// locked through the transition so recovery cannot close admission between the Ready check
    /// and the durable status write. Callers must not use this to grant authority or enable work.
    pub(crate) fn while_project_ready_status<T>(
        &self,
        project: ProjectId,
        transition: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let gate = self.lock_recovery_gate()?;
        let exists = self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !exists {
            return Err(StoreError::ProjectNotFound);
        }
        let Some(state) = gate.projects.get(&project) else {
            return Err(StoreError::RecoveryRequired);
        };
        if state.admission != AdmissionState::Ready {
            return Err(if state.recovery.is_some() {
                StoreError::RecoveryInProgress
            } else {
                StoreError::RecoveryRequired
            });
        }
        if state.recovery.is_some() {
            return Err(StoreError::RecoveryInProgress);
        }
        transition()
    }

    /// Runs a transition under one live, otherwise exclusive, ordinary operation while admission
    /// is Ready. The gate lock is held through the transition so recovery cannot close between
    /// authorization and its durable commit.
    ///
    /// This is for state changes that reopen work, such as automatic seat handback. The operation
    /// must be unbound and have no in-flight calls or children before this method enters it.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] for a foreign, abandoned, or run-bound
    /// operation, [`StoreError::RecoveryRequired`] or [`StoreError::RecoveryInProgress`] when the
    /// project is not Ready, [`StoreError::RecoveryBlocked`] when another operation is live, or
    /// [`StoreError::OperationNotQuiescent`] while the operation has active calls or children.
    pub(crate) fn while_exclusive_ready_operation<T>(
        &self,
        operation: &ProjectOperationRef,
        transition: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        if !Arc::ptr_eq(&self.inner, &operation.inner) {
            return Err(StoreError::InvalidOperationPermit);
        }
        let mut gate = self.lock_recovery_gate()?;
        let state = gate
            .projects
            .get_mut(&operation.project)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if state.admission != AdmissionState::Ready {
            return Err(if state.recovery.is_some() {
                StoreError::RecoveryInProgress
            } else {
                StoreError::RecoveryRequired
            });
        }
        if state.operations.len() != 1 {
            return Err(StoreError::RecoveryBlocked);
        }
        let current = state
            .operations
            .get_mut(&operation.token)
            .filter(|current| current.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if current.run.is_some() || current.generation.is_some() {
            return Err(StoreError::InvalidOperationPermit);
        }
        if current.in_flight != 0 || current.children != 0 {
            return Err(StoreError::OperationNotQuiescent);
        }
        current.in_flight = 1;

        let result = transition();

        if let Some(current) = gate
            .projects
            .get_mut(&operation.project)
            .and_then(|state| state.operations.get_mut(&operation.token))
        {
            current.in_flight = current.in_flight.saturating_sub(1);
        }
        result
    }

    /// Runs a transition under a counted operation use while admission remains Ready.
    ///
    /// Unlike [`Self::while_exclusive_ready_operation`], this permits other live operations and
    /// run-bound operations. Use it only for transitions that do not claim quiescence or exclusive
    /// custody, such as revoking a pause marker. The gate lock remains held through the durable
    /// transition so recovery cannot close admission between authorization and commit.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] for a foreign, abandoned, or mismatched
    /// operation, [`StoreError::RecoveryRequired`] or [`StoreError::RecoveryInProgress`] when the
    /// project is not Ready, or a database/transition error.
    pub(crate) fn while_ready_operation<T>(
        &self,
        operation: &ProjectOperationRef,
        project: ProjectId,
        transition: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        if !Arc::ptr_eq(&self.inner, &operation.inner) || operation.project != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let mut gate = self.lock_recovery_gate()?;
        let state = gate
            .projects
            .get_mut(&project)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if state.admission != AdmissionState::Ready {
            return Err(if state.recovery.is_some() {
                StoreError::RecoveryInProgress
            } else {
                StoreError::RecoveryRequired
            });
        }
        if state.recovery.is_some() {
            return Err(StoreError::RecoveryInProgress);
        }
        let current = state
            .operations
            .get_mut(&operation.token)
            .filter(|current| current.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        current.in_flight = current
            .in_flight
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;

        let result = transition();

        if let Some(current) = gate
            .projects
            .get_mut(&project)
            .and_then(|state| state.operations.get_mut(&operation.token))
        {
            current.in_flight = current.in_flight.saturating_sub(1);
        }
        result
    }

    /// Completes recovery after verifying the durable dispatch-safety predicate under the same
    /// Store connection serialization used by mutations. The lease is consumed on success.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryBlocked`] while any operation/use remains active or the
    /// durable state is not safe to dispatch, [`StoreError::InvalidRecoveryLease`] for a stale or
    /// foreign lease, or a database/lock error.
    pub fn finish_project_recovery(&self, mut lease: RecoveryLease) -> Result<(), StoreError> {
        if !Arc::ptr_eq(&self.inner, &lease.inner) {
            return Err(StoreError::InvalidRecoveryLease);
        }
        let mut gate = self.lock_recovery_gate()?;
        let state = gate
            .projects
            .get_mut(&lease.project)
            .ok_or(StoreError::InvalidRecoveryLease)?;
        let recovery = state
            .recovery
            .as_ref()
            .filter(|recovery| recovery.token == lease.token && recovery.owner_live)
            .ok_or(StoreError::InvalidRecoveryLease)?;
        if recovery.in_flight != 0 || !state.operations.is_empty() {
            return Err(StoreError::RecoveryBlocked);
        }

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let unsafe_state = project_has_recovery_blockers(&transaction, lease.project)?;
            if unsafe_state {
                return Err(StoreError::RecoveryBlocked);
            }
            transaction.commit()?;
            Ok(())
        })?;

        state.recovery = None;
        state.admission = AdmissionState::Ready;
        lease.active = false;
        Ok(())
    }

    fn complete_project_generation(
        &self,
        mut permit: ProjectOperationPermit,
    ) -> Result<(), StoreError> {
        let result = (|| {
            if !Arc::ptr_eq(&self.inner, &permit.inner) {
                return Err(StoreError::InvalidOperationPermit);
            }
            let mut gate = self.lock_recovery_gate()?;
            let state = gate
                .projects
                .get(&permit.project)
                .ok_or(StoreError::InvalidOperationPermit)?;
            let operation = state
                .operations
                .get(&permit.token)
                .filter(|operation| operation.owner_live)
                .ok_or(StoreError::InvalidOperationPermit)?;
            let (run, attempt) = operation
                .generation
                .ok_or(StoreError::InvalidOperationPermit)?;
            if operation.in_flight != 0 || operation.children != 0 {
                return Err(StoreError::OperationNotQuiescent);
            }

            self.with_connection(|connection| {
                let transaction = connection.transaction_with_behavior(
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                let record: Option<(String, String, bool)> = transaction
                    .query_row(
                        "SELECT r.state,a.state,EXISTS(SELECT 1 FROM attempts active WHERE active.run_id=r.id AND active.state='running') FROM runs r JOIN attempts a ON a.run_id=r.id WHERE r.id=?1 AND a.attempt_id=?2 AND r.project_id=?3",
                        rusqlite::params![run.to_string(), attempt.to_string(), permit.project.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let Some((run_state, attempt_state, has_running_attempt)) = record else {
                    return Err(StoreError::InvalidTransition);
                };
                if matches!(parse_run_state(&run_state)?, hull_core::RunState::Running | hull_core::RunState::Uncertain)
                    || parse_attempt_state(&attempt_state)? == hull_core::AttemptState::Running
                    || has_running_attempt
                {
                    return Err(StoreError::OperationNotQuiescent);
                }
                let unresolved: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))\n                     OR EXISTS(SELECT 1 FROM staged_writes WHERE project_id=?2 AND run_id=?1 AND state='pending')",
                    rusqlite::params![run.to_string(), permit.project.to_string()],
                    |row| row.get(0),
                )?;
                if unresolved {
                    return Err(StoreError::RecoveryBlocked);
                }
                transaction.commit()?;
                Ok(())
            })?;
            remove_operation(&mut gate, permit.project, permit.token, true)
        })();
        if result.is_ok() {
            permit.active = false;
        }
        result
    }

    pub(crate) fn lock_recovery_gate(&self) -> Result<MutexGuard<'_, RecoveryGate>, StoreError> {
        self.inner.recovery_gate.lock().map_err(|source| {
            StoreError::caused(StoreError::Poisoned, PoisonedStoreMutex(source.to_string()))
        })
    }
}

impl RecoveryGate {
    fn next_token(&mut self) -> Result<u64, StoreError> {
        self.next_token = self
            .next_token
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;
        Ok(self.next_token)
    }

    pub(crate) fn mark_new_project_ready(&mut self, project: ProjectId) -> Result<(), StoreError> {
        let state = self.projects.entry(project).or_default();
        if state.recovery.is_some() || !state.operations.is_empty() {
            return Err(StoreError::RecoveryBlocked);
        }
        state.admission = AdmissionState::Ready;
        Ok(())
    }
}

impl ProjectOperationPermit {
    /// Returns a non-owning reference for one or more Store calls. Cloning the reference does not
    /// keep the operation alive after this owner is dropped.
    #[must_use]
    pub fn as_ref(&self) -> ProjectOperationRef {
        ProjectOperationRef {
            inner: Arc::clone(&self.inner),
            project: self.project,
            token: self.token,
        }
    }

    /// Binds this operation to an admitted run and attempt. Retry admission may update the attempt
    /// for the same run; completion verifies the persisted run and attempt state.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] if this owner is stale or already bound to
    /// a different run.
    pub fn bind_generation(
        &self,
        run: hull_core::RunId,
        attempt: hull_core::AttemptId,
    ) -> Result<(), StoreError> {
        let mut gate = lock_inner_gate(&self.inner)?;
        let operation = gate
            .projects
            .get_mut(&self.project)
            .and_then(|state| state.operations.get_mut(&self.token))
            .filter(|operation| operation.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if operation.run.is_some_and(|bound_run| bound_run != run) {
            return Err(StoreError::InvalidOperationPermit);
        }
        operation.run = Some(run);
        if operation
            .generation
            .is_some_and(|(bound_run, _)| bound_run != run)
        {
            return Err(StoreError::InvalidOperationPermit);
        }
        operation.generation = Some((run, attempt));
        Ok(())
    }

    /// Completes the operation only after its persisted run, attempt, effect and staged-write
    /// state is terminal and all child workers and Store calls have quiesced.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the durable terminal predicate or permit state is not
    /// satisfied.
    pub fn complete_generation(self, store: &Store) -> Result<(), StoreError> {
        store.complete_project_generation(self)
    }

    /// Completes a durable Store operation that did not bind a run or spawn dependent work.
    ///
    /// This is for short project commands such as recording a held user delivery. Execution
    /// mutations must use run-bound calls and finish through [`Self::complete_generation`].
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::OperationNotQuiescent`] while a Store call or child remains active,
    /// or [`StoreError::InvalidOperationPermit`] if this permit was bound to a run or is stale.
    pub fn complete_without_generation(mut self, store: &Store) -> Result<(), StoreError> {
        let result = (|| {
            if !Arc::ptr_eq(&self.inner, &store.inner) {
                return Err(StoreError::InvalidOperationPermit);
            }
            let mut gate = store.lock_recovery_gate()?;
            let operation = gate
                .projects
                .get(&self.project)
                .and_then(|state| state.operations.get(&self.token))
                .filter(|operation| operation.owner_live)
                .ok_or(StoreError::InvalidOperationPermit)?;
            if operation.run.is_some() || operation.generation.is_some() {
                return Err(StoreError::InvalidOperationPermit);
            }
            if operation.in_flight != 0 || operation.children != 0 {
                return Err(StoreError::OperationNotQuiescent);
            }
            remove_operation(&mut gate, self.project, self.token, true)
        })();
        if result.is_ok() {
            self.active = false;
        }
        result
    }

    /// Completes an operation whose run-scoped admission was rejected before its requested
    /// attempt was durably admitted.
    ///
    /// The first `enter_run` binds the requested run before a Store transaction so competing
    /// calls cannot race admission. A cancelled caller may reach cleanup before a queued blocking
    /// Store closure entered, so the durable check also accepts an unbound operation. If the
    /// transaction rejected, this method permits cleanup only when the database independently
    /// proves that the requested attempt was not created, no attempt is running, and no staged
    /// install remains pending. Older uncertain effects are preserved, but they close project
    /// admission and require recovery before another operation can start. This is not a substitute
    /// for completing an admitted generation or resolving those older effects. If the operation is
    /// already generation-bound, its exact `(run, attempt)` must match and that attempt must still
    /// be absent.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] if the Store, bound run, or operation state
    /// does not match. Returns [`StoreError::InvalidTransition`] if the requested attempt already
    /// exists, [`StoreError::OperationNotQuiescent`] if the run is active, or
    /// [`StoreError::RecoveryBlocked`] if a staged install remains pending.
    pub fn complete_rejected_run_admission(
        mut self,
        store: &Store,
        run: hull_core::RunId,
        attempt: hull_core::AttemptId,
    ) -> Result<(), StoreError> {
        let result = (|| {
            if !Arc::ptr_eq(&self.inner, &store.inner) {
                return Err(StoreError::InvalidOperationPermit);
            }
            let mut gate = store.lock_recovery_gate()?;
            let operation = gate
                .projects
                .get(&self.project)
                .and_then(|state| state.operations.get(&self.token))
                .filter(|operation| operation.owner_live)
                .ok_or(StoreError::InvalidOperationPermit)?;
            if operation.run.is_some_and(|bound_run| bound_run != run)
                || operation
                    .generation
                    .is_some_and(|(bound_run, bound_attempt)| {
                        bound_run != run || bound_attempt != attempt
                    })
            {
                return Err(StoreError::InvalidOperationPermit);
            }
            if operation.in_flight != 0 || operation.children != 0 {
                return Err(StoreError::OperationNotQuiescent);
            }

            let unsafe_project_state = store.with_connection(|connection| {
                let transaction = connection.transaction_with_behavior(
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                let other_project_run: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1 AND project_id<>?2)",
                    rusqlite::params![run.to_string(), self.project.to_string()],
                    |row| row.get(0),
                )?;
                if other_project_run {
                    return Err(StoreError::InvalidOperationPermit);
                }
                let record: Option<(String, bool)> = transaction
                    .query_row(
                        "SELECT r.state,
                         EXISTS(SELECT 1 FROM attempts a WHERE a.run_id=r.id AND a.state='running')
                         FROM runs r WHERE r.id=?1 AND r.project_id=?2",
                        rusqlite::params![run.to_string(), self.project.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let requested_attempt_exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
                    rusqlite::params![run.to_string(), attempt.to_string()],
                    |row| row.get(0),
                )?;
                let pending_install: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM staged_writes WHERE project_id=?2 AND run_id=?1 AND state='pending')",
                    rusqlite::params![run.to_string(), self.project.to_string()],
                    |row| row.get(0),
                )?;
                if requested_attempt_exists {
                    return Err(StoreError::InvalidTransition);
                }
                if let Some((state, running_attempt)) = record {
                    if matches!(
                        parse_run_state(&state)?,
                        hull_core::RunState::Running | hull_core::RunState::Uncertain
                    ) || running_attempt
                    {
                        return Err(StoreError::OperationNotQuiescent);
                    }
                    if pending_install {
                        return Err(StoreError::RecoveryBlocked);
                    }
                } else {
                    let orphaned_state: bool = transaction.query_row(
                        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1)
                         OR EXISTS(SELECT 1 FROM effects WHERE run_id=?1)
                         OR EXISTS(SELECT 1 FROM staged_writes WHERE project_id=?2 AND run_id=?1)",
                        rusqlite::params![run.to_string(), self.project.to_string()],
                        |row| row.get(0),
                    )?;
                    if orphaned_state || pending_install {
                        return Err(StoreError::RecoveryBlocked);
                    }
                }
                let unsafe_project_state = project_has_recovery_blockers(&transaction, self.project)?;
                transaction.commit()?;
                Ok(unsafe_project_state)
            })?;
            if unsafe_project_state {
                let state = gate
                    .projects
                    .get_mut(&self.project)
                    .ok_or(StoreError::InvalidOperationPermit)?;
                state.admission = AdmissionState::Closing;
            }
            remove_operation(&mut gate, self.project, self.token, true)
        })();
        if result.is_ok() {
            self.active = false;
        }
        result
    }

    /// Creates a separately counted child for dependent work that must outlive this operation's
    /// current stack, such as a Runtime-owned process or terminal session.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] if this permit has been abandoned or the
    /// gate is poisoned.
    pub fn fork_worker(&self) -> Result<ProjectWorkerPermit, StoreError> {
        let mut gate = lock_inner_gate(&self.inner)?;
        let token = gate.next_token()?;
        let state = gate
            .projects
            .get_mut(&self.project)
            .ok_or(StoreError::InvalidOperationPermit)?;
        let parent = state
            .operations
            .get_mut(&self.token)
            .filter(|operation| operation.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        parent.children = parent
            .children
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;
        state.operations.insert(
            token,
            OperationState {
                parent: Some(self.token),
                children: 0,
                in_flight: 0,
                owner_live: true,
                run: None,
                generation: None,
            },
        );
        Ok(ProjectWorkerPermit {
            inner: Arc::clone(&self.inner),
            project: self.project,
            token,
            active: true,
        })
    }
}

impl ProjectOperationRef {
    /// Returns the project this reference is scoped to.
    #[must_use]
    pub(crate) fn project(&self) -> ProjectId {
        self.project
    }

    /// Closes project admission when an operation may have left an effect unreconciled.
    /// Existing Store calls drain normally, but no admitted operation can start another call.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] for a stale reference or
    /// [`StoreError::Poisoned`] if the gate lock is poisoned.
    pub fn require_recovery(&self) -> Result<(), StoreError> {
        let mut gate = lock_inner_gate(&self.inner)?;
        let removable = {
            let state = gate
                .projects
                .get_mut(&self.project)
                .ok_or(StoreError::InvalidOperationPermit)?;
            if !state.operations.contains_key(&self.token) {
                return Err(StoreError::InvalidOperationPermit);
            }
            state.admission = AdmissionState::Closing;
            state
                .operations
                .iter_mut()
                .filter_map(|(token, operation)| {
                    operation.owner_live = false;
                    (operation.in_flight == 0 && operation.children == 0).then_some(*token)
                })
                .collect::<Vec<_>>()
        };
        for token in removable {
            if gate
                .projects
                .get(&self.project)
                .is_some_and(|state| state.operations.contains_key(&token))
            {
                remove_operation(&mut gate, self.project, token, false)?;
            }
        }
        Ok(())
    }

    /// Binds an admitted generation before its Store call returns to the Runtime owner.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] if the owner was abandoned, the permit is
    /// stale, or it is already bound to another run.
    pub(crate) fn bind_generation(
        &self,
        run: hull_core::RunId,
        attempt: hull_core::AttemptId,
    ) -> Result<(), StoreError> {
        let mut gate = lock_inner_gate(&self.inner)?;
        let operation = gate
            .projects
            .get_mut(&self.project)
            .and_then(|state| state.operations.get_mut(&self.token))
            .filter(|operation| operation.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if operation.run.is_some_and(|bound_run| bound_run != run)
            || operation
                .generation
                .is_some_and(|(bound_run, _)| bound_run != run)
        {
            return Err(StoreError::InvalidOperationPermit);
        }
        operation.run = Some(run);
        operation.generation = Some((run, attempt));
        Ok(())
    }

    /// Begins a counted use for a Store call. The caller must retain the returned guard until the
    /// complete call, including any filesystem work, has returned.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] when the reference belongs to another
    /// Store/project or its owner has been abandoned, and [`StoreError::Poisoned`] if the gate
    /// mutex is poisoned.
    pub fn enter(
        &self,
        store: &Store,
        project: ProjectId,
    ) -> Result<ProjectOperationUse, StoreError> {
        if !Arc::ptr_eq(&self.inner, &store.inner) || project != self.project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let mut gate = store.lock_recovery_gate()?;
        let operation = gate
            .projects
            .get_mut(&project)
            .and_then(|state| state.operations.get_mut(&self.token))
            .filter(|operation| operation.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        operation.in_flight = operation
            .in_flight
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;
        Ok(ProjectOperationUse {
            inner: Arc::clone(&self.inner),
            project,
            token: self.token,
            active: true,
        })
    }

    /// Enters a counted Store call bound to this operation's single run.
    ///
    /// The first run mutation binds an otherwise unbound operation. Later calls must name the
    /// same run, preventing a project-scoped operation from mutating an unrelated generation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] for a foreign, abandoned, or differently
    /// bound run, and [`StoreError::Poisoned`] if the gate mutex is poisoned.
    pub fn enter_run(
        &self,
        store: &Store,
        run: hull_core::RunId,
    ) -> Result<ProjectOperationUse, StoreError> {
        if !Arc::ptr_eq(&self.inner, &store.inner) {
            return Err(StoreError::InvalidOperationPermit);
        }
        let mut gate = store.lock_recovery_gate()?;
        let operation = gate
            .projects
            .get_mut(&self.project)
            .and_then(|state| state.operations.get_mut(&self.token))
            .filter(|operation| operation.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        match operation.run {
            Some(bound_run) if bound_run != run => {
                return Err(StoreError::InvalidOperationPermit);
            }
            None => operation.run = Some(run),
            Some(_) => {}
        }
        operation.in_flight = operation
            .in_flight
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;
        Ok(ProjectOperationUse {
            inner: Arc::clone(&self.inner),
            project: self.project,
            token: self.token,
            active: true,
        })
    }
}

impl ProjectWorkerPermit {
    /// Returns a non-owning reference for Store calls made by this worker.
    #[must_use]
    pub fn as_ref(&self) -> ProjectWorkerRef {
        ProjectWorkerRef {
            inner: Arc::clone(&self.inner),
            project: self.project,
            token: self.token,
        }
    }

    /// Completes the child only after its external work has actually quiesced and its dependent
    /// Store receipts have been committed. Runtime call sites, not model or user data, are the
    /// trusted completion authority.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::OperationNotQuiescent`] while a use or dependent child remains, or
    /// [`StoreError::InvalidOperationPermit`] for a stale/foreign child.
    #[doc(hidden)]
    pub fn complete_after_quiescence(mut self) -> Result<(), StoreError> {
        let mut gate = lock_inner_gate(&self.inner)?;
        remove_operation(&mut gate, self.project, self.token, true)?;
        self.active = false;
        Ok(())
    }
}

impl ProjectWorkerRef {
    /// Starts a counted Store call for this worker.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidOperationPermit`] when the reference belongs to another
    /// Store/project or its worker has been abandoned, and [`StoreError::Poisoned`] if the gate
    /// mutex is poisoned.
    pub fn enter(
        &self,
        store: &Store,
        project: ProjectId,
    ) -> Result<ProjectOperationUse, StoreError> {
        if !Arc::ptr_eq(&self.inner, &store.inner) || project != self.project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let mut gate = store.lock_recovery_gate()?;
        let operation = gate
            .projects
            .get_mut(&project)
            .and_then(|state| state.operations.get_mut(&self.token))
            .filter(|operation| operation.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        operation.in_flight = operation
            .in_flight
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;
        Ok(ProjectOperationUse {
            inner: Arc::clone(&self.inner),
            project,
            token: self.token,
            active: true,
        })
    }
}

impl ProjectOperationUse {
    fn release(&mut self) {
        if !self.active {
            return;
        }
        if let Ok(mut gate) = lock_inner_gate(&self.inner) {
            let remove = if let Some(state) = gate.projects.get_mut(&self.project) {
                if let Some(operation) = state.operations.get_mut(&self.token) {
                    operation.in_flight = operation.in_flight.saturating_sub(1);
                    !operation.owner_live && operation.in_flight == 0 && operation.children == 0
                } else {
                    false
                }
            } else {
                false
            };
            if remove {
                let _ = remove_operation(&mut gate, self.project, self.token, false);
            }
        }
        self.active = false;
    }
}

impl Drop for ProjectOperationUse {
    fn drop(&mut self) {
        self.release();
    }
}

impl Drop for ProjectOperationPermit {
    fn drop(&mut self) {
        if self.active {
            abandon_operation(&self.inner, self.project, self.token);
            self.active = false;
        }
    }
}

impl Drop for ProjectWorkerPermit {
    fn drop(&mut self) {
        if self.active {
            abandon_operation(&self.inner, self.project, self.token);
            self.active = false;
        }
    }
}

impl RecoveryLease {
    /// Returns a non-owning reference for recovery calls. Clones do not retain recovery ownership.
    #[must_use]
    pub fn as_ref(&self) -> RecoveryRef {
        RecoveryRef {
            inner: Arc::clone(&self.inner),
            project: self.project,
            token: self.token,
        }
    }

    /// Completes recovery after the caller has reconciled all actionable records. The Store
    /// performs a final durable safety predicate before reopening admissions.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryBlocked`] if operations remain active or durable state is
    /// unsafe, [`StoreError::InvalidRecoveryLease`] if this lease is stale or belongs to another
    /// Store, or a database/lock error.
    pub fn finish(self, store: &Store) -> Result<(), StoreError> {
        store.finish_project_recovery(self)
    }
}

impl RecoveryRef {
    /// Starts a counted recovery Store call.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidRecoveryLease`] when the reference belongs to another
    /// Store/project or its lease has been abandoned, and [`StoreError::Poisoned`] if the gate
    /// mutex is poisoned.
    pub fn enter(&self, store: &Store, project: ProjectId) -> Result<RecoveryUse, StoreError> {
        if !Arc::ptr_eq(&self.inner, &store.inner) || project != self.project {
            return Err(StoreError::InvalidRecoveryLease);
        }
        let mut gate = store.lock_recovery_gate()?;
        let recovery = gate
            .projects
            .get_mut(&project)
            .and_then(|state| state.recovery.as_mut())
            .filter(|recovery| recovery.token == self.token && recovery.owner_live)
            .ok_or(StoreError::InvalidRecoveryLease)?;
        recovery.in_flight = recovery
            .in_flight
            .checked_add(1)
            .ok_or(StoreError::RecoveryTokenExhausted)?;
        Ok(RecoveryUse {
            inner: Arc::clone(&self.inner),
            project,
            token: self.token,
            active: true,
        })
    }
}

impl RecoveryUse {
    fn release(&mut self) {
        if !self.active {
            return;
        }
        if let Ok(mut gate) = lock_inner_gate(&self.inner)
            && let Some(state) = gate.projects.get_mut(&self.project)
            && let Some(recovery) = state.recovery.as_mut()
            && recovery.token == self.token
        {
            recovery.in_flight = recovery.in_flight.saturating_sub(1);
            if !recovery.owner_live && recovery.in_flight == 0 {
                state.recovery = None;
            }
        }
        self.active = false;
    }
}

impl Drop for RecoveryUse {
    fn drop(&mut self) {
        self.release();
    }
}

impl Drop for RecoveryLease {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if let Ok(mut gate) = lock_inner_gate(&self.inner)
            && let Some(state) = gate.projects.get_mut(&self.project)
        {
            state.admission = AdmissionState::Closing;
            if let Some(recovery) = state.recovery.as_mut()
                && recovery.token == self.token
            {
                recovery.owner_live = false;
                if recovery.in_flight == 0 {
                    state.recovery = None;
                }
            }
        }
        self.active = false;
    }
}

fn lock_inner_gate(inner: &StoreInner) -> Result<MutexGuard<'_, RecoveryGate>, StoreError> {
    inner.recovery_gate.lock().map_err(|source| {
        StoreError::caused(StoreError::Poisoned, PoisonedStoreMutex(source.to_string()))
    })
}

fn abandon_operation(inner: &StoreInner, project: ProjectId, token: u64) {
    if let Ok(mut gate) = lock_inner_gate(inner) {
        let remove = if let Some(state) = gate.projects.get_mut(&project) {
            state.admission = AdmissionState::Closing;
            if let Some(operation) = state.operations.get_mut(&token) {
                operation.owner_live = false;
                operation.in_flight == 0 && operation.children == 0
            } else {
                false
            }
        } else {
            false
        };
        if remove {
            let _ = remove_operation(&mut gate, project, token, false);
        }
    }
}

fn remove_operation(
    gate: &mut RecoveryGate,
    project: ProjectId,
    token: u64,
    require_quiescent: bool,
) -> Result<(), StoreError> {
    let state = gate
        .projects
        .get_mut(&project)
        .ok_or(StoreError::InvalidOperationPermit)?;
    let operation = state
        .operations
        .get(&token)
        .ok_or(StoreError::InvalidOperationPermit)?;
    if operation.in_flight != 0 || operation.children != 0 {
        return Err(if require_quiescent {
            StoreError::OperationNotQuiescent
        } else {
            StoreError::RecoveryBlocked
        });
    }
    let parent = operation.parent;
    state.operations.remove(&token);
    if let Some(parent_token) = parent
        && let Some(parent) = state.operations.get_mut(&parent_token)
    {
        parent.children = parent.children.saturating_sub(1);
        if !parent.owner_live && parent.in_flight == 0 && parent.children == 0 {
            state.operations.remove(&parent_token);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, ProjectId};

    fn store_with_project() -> (tempfile::TempDir, Store, ProjectId) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store =
            Store::open(directory.path().join("recovery-gate.sqlite3")).expect("store opens");
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Gate test")
            .expect("project is created");
        (directory, store, project)
    }

    #[test]
    fn abandoned_operation_invalidates_closing_gate_until_store_calls_drain() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let reference = permit.as_ref();
        let in_flight = reference
            .enter(&store, project)
            .expect("Store call enters before recovery");

        drop(permit);
        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));

        drop(in_flight);
        let RecoveryStart::Lease(lease) = store
            .begin_project_recovery(project)
            .expect("recovery can retry after the last Store call drains")
        else {
            panic!("closing project must yield a recovery lease");
        };
        lease.finish(&store).expect("safe project reopens");
        assert!(matches!(
            store.begin_project_recovery(project),
            Ok(RecoveryStart::AlreadyReady)
        ));
    }

    #[test]
    fn requiring_recovery_closes_operation_and_waits_for_active_store_calls() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let reference = permit.as_ref();
        let sibling = store
            .begin_project_operation(project)
            .expect("concurrent operation is admitted");
        let sibling_reference = sibling.as_ref();
        let in_flight = reference
            .enter(&store, project)
            .expect("Store call enters before cutoff");
        let sibling_in_flight = sibling_reference
            .enter(&store, project)
            .expect("concurrent Store call enters before cutoff");

        reference
            .require_recovery()
            .expect("uncertain operation closes admission");
        assert!(matches!(
            reference.enter(&store, project),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(matches!(
            sibling_reference.enter(&store, project),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));

        drop(in_flight);
        drop(sibling_in_flight);
        let RecoveryStart::Lease(lease) = store
            .begin_project_recovery(project)
            .expect("recovery can start after active Store calls drain")
        else {
            panic!("closed project must yield a recovery lease");
        };
        drop(lease);
        drop(sibling);
        drop(permit);
    }

    #[test]
    fn abandoned_admission_cannot_bind_during_an_in_flight_store_call() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let reference = permit.as_ref();
        let in_flight = reference
            .enter(&store, project)
            .expect("Store admission call starts");
        drop(permit);

        assert!(matches!(
            reference.bind_generation(hull_core::RunId::new(), hull_core::AttemptId::new()),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));
        drop(in_flight);

        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("abandoned Store call can drain before recovery retries")
        else {
            panic!("abandoned operation must not leave the project ready");
        };
        recovery
            .finish(&store)
            .expect("recovery opens after safe check");
    }

    #[test]
    fn operation_reference_remains_bound_to_its_first_run() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let reference = permit.as_ref();
        let run = hull_core::RunId::new();
        let call = reference
            .enter_run(&store, run)
            .expect("first run binds the operation");
        drop(call);

        assert!(matches!(
            reference.enter_run(&store, hull_core::RunId::new()),
            Err(StoreError::InvalidOperationPermit)
        ));
        drop(permit);
    }

    #[test]
    fn bind_generation_preserves_poisoned_gate_source() {
        use std::error::Error as _;

        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let inner = Arc::clone(&permit.inner);
        let poison_result = std::thread::spawn(move || {
            let _guard = inner
                .recovery_gate
                .lock()
                .expect("gate is initially healthy");
            panic!("poison recovery gate for regression test");
        })
        .join();
        assert!(poison_result.is_err());

        let error = permit
            .bind_generation(hull_core::RunId::new(), hull_core::AttemptId::new())
            .expect_err("poisoned gate must fail closed");
        assert!(error.is_kind(&StoreError::Poisoned));
        assert_eq!(error.to_string(), "database mutex was poisoned");
        assert!(
            error
                .source()
                .and_then(|source| source.downcast_ref::<PoisonedStoreMutex>())
                .is_some()
        );
    }

    #[test]
    fn rejected_run_admission_can_release_only_after_durable_quiescence_check() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let run = hull_core::RunId::new();
        let call = permit
            .as_ref()
            .enter_run(&store, run)
            .expect("attempted admission binds the operation to its run");
        drop(call);

        permit
            .complete_rejected_run_admission(&store, run, hull_core::AttemptId::new())
            .expect("absent run and work prove rejected admission left no durable effects");
        assert!(matches!(
            store.begin_project_recovery(project),
            Ok(RecoveryStart::AlreadyReady)
        ));
        let next = store
            .begin_project_operation(project)
            .expect("successful cleanup leaves ordinary admission available");
        next.complete_without_generation(&store)
            .expect("empty operation completes");
    }

    #[test]
    fn queued_run_admission_cannot_enter_after_rejected_admission_cleanup() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let reference = permit.as_ref();
        let run = hull_core::RunId::new();

        permit
            .complete_rejected_run_admission(&store, run, hull_core::AttemptId::new())
            .expect("absent run proves queued closure did not commit work");
        assert!(matches!(
            reference.enter_run(&store, run),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(matches!(
            store.begin_project_recovery(project),
            Ok(RecoveryStart::AlreadyReady)
        ));
    }

    #[test]
    fn rejected_run_admission_cannot_complete_an_active_durable_run() {
        let (_directory, store, project) = store_with_project();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let run = hull_core::RunId::new();
        let call = permit
            .as_ref()
            .enter_run(&store, run)
            .expect("attempted admission binds the operation to its run");
        drop(call);

        store
            .with_connection(|connection| {
                let task = hull_core::TaskId::new();
                connection.execute(
                    "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, 'Active run fixture')",
                    rusqlite::params![task.to_string(), project.to_string()],
                )?;
                connection.execute(
                    "INSERT INTO runs(id, project_id, task_id, context_json, state, owner_seat, owner_generation)
                     VALUES (?1, ?2, ?3, '{}', 'running', ?4, 1)",
                    rusqlite::params![
                        run.to_string(),
                        project.to_string(),
                        task.to_string(),
                        hull_core::SeatId::new().to_string(),
                    ],
                )?;
                Ok(())
            })
            .expect("active durable run is seeded");

        assert!(matches!(
            permit.complete_rejected_run_admission(&store, run, hull_core::AttemptId::new(),),
            Err(StoreError::OperationNotQuiescent)
        ));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("abandoned failed-admission permit closes the gate for recovery")
        else {
            panic!("closing project must yield a recovery lease");
        };
        assert!(matches!(
            recovery.finish(&store),
            Err(StoreError::RecoveryBlocked)
        ));
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
    }

    #[test]
    fn rejected_retry_cleanup_preserves_older_uncertain_effects_and_requires_recovery() {
        let (_directory, store, project) = store_with_project();
        let run = hull_core::RunId::new();
        let task = hull_core::TaskId::new();
        let seat = hull_core::SeatId::new();
        let prior_attempt = hull_core::AttemptId::new();
        let rejected_attempt = hull_core::AttemptId::new();
        let effect = hull_core::EffectId::new();
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, 'Interrupted retry fixture')",
                    rusqlite::params![task.to_string(), project.to_string()],
                )?;
                connection.execute(
                    "INSERT INTO runs(id, project_id, task_id, context_json, state, owner_seat, owner_generation)
                     VALUES (?1, ?2, ?3, '{}', 'interrupted', ?4, 1)",
                    rusqlite::params![run.to_string(), project.to_string(), task.to_string(), seat.to_string()],
                )?;
                connection.execute(
                    "INSERT INTO attempts(run_id, attempt_id, state, route_json, owner_seat, owner_generation)
                     VALUES (?1, ?2, 'interrupted', '{}', ?3, 1)",
                    rusqlite::params![run.to_string(), prior_attempt.to_string(), seat.to_string()],
                )?;
                connection.execute(
                    "INSERT INTO effects(effect_id, run_id, attempt_id, call_id, tool_name, arguments_hash, state)
                     VALUES (?1, ?2, ?3, 'call-1', 'tool', 'hash', 'unknown')",
                    rusqlite::params![effect.to_string(), run.to_string(), prior_attempt.to_string()],
                )?;
                Ok(())
            })
            .expect("interrupted run with older uncertain effect is seeded");

        let permit = store
            .begin_project_operation(project)
            .expect("retry admission is admitted");
        let call = permit
            .as_ref()
            .enter_run(&store, run)
            .expect("attempted retry binds the existing run");
        permit
            .bind_generation(run, rejected_attempt)
            .expect("admitted generation binds the requested attempt");
        drop(call);
        permit
            .complete_rejected_run_admission(&store, run, rejected_attempt)
            .expect("rejected attempt is absent and old uncertainty is not rewritten");

        store
            .with_connection(|connection| {
                let (state, attempt_id): (String, String) = connection.query_row(
                    "SELECT state, attempt_id FROM effects WHERE effect_id=?1",
                    [effect.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                assert_eq!(state, "unknown");
                assert_eq!(attempt_id, prior_attempt.to_string());
                let attempt_exists: bool = connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
                    rusqlite::params![run.to_string(), rejected_attempt.to_string()],
                    |row| row.get(0),
                )?;
                assert!(!attempt_exists);
                Ok(())
            })
            .expect("prior uncertainty remains intact");
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("closed project admits its recovery owner")
        else {
            panic!("unresolved effects must keep the project closed");
        };
        assert!(matches!(
            recovery.finish(&store),
            Err(StoreError::RecoveryBlocked)
        ));
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
    }

    #[test]
    fn rejected_admission_cleanup_rejects_a_different_bound_attempt() {
        let (_directory, store, project) = store_with_project();
        let run = hull_core::RunId::new();
        let admitted_attempt = hull_core::AttemptId::new();
        let wrong_attempt = hull_core::AttemptId::new();
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        drop(
            permit
                .as_ref()
                .enter_run(&store, run)
                .expect("attempted admission binds the run"),
        );
        permit
            .bind_generation(run, admitted_attempt)
            .expect("admission binds the requested attempt");

        assert!(matches!(
            permit.complete_rejected_run_admission(&store, run, wrong_attempt),
            Err(StoreError::InvalidOperationPermit)
        ));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("mismatched cleanup abandons the permit safely")
        else {
            panic!("abandoned operation must close the project");
        };
        recovery
            .finish(&store)
            .expect("empty durable state is safe to reopen");
    }

    #[test]
    fn child_worker_keeps_project_closed_after_parent_abandons() {
        let (_directory, store, project) = store_with_project();
        let parent = store
            .begin_project_operation(project)
            .expect("parent operation is admitted");
        let child = parent.fork_worker().expect("dependent child is counted");
        drop(parent);
        let child_call = child
            .as_ref()
            .enter(&store, project)
            .expect("existing child may finish while project is closing");
        drop(child);
        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));
        drop(child_call);

        let RecoveryStart::Lease(lease) = store
            .begin_project_recovery(project)
            .expect("recovery waits for the child and abandoned parent to drain")
        else {
            panic!("closing project must yield a recovery lease");
        };
        lease.finish(&store).expect("safe project reopens");
    }

    #[test]
    fn dropped_recovery_lease_cannot_be_replaced_until_its_calls_drain() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("recovery-gate.sqlite3");
        let project = ProjectId::new();
        let initial = Store::open(&path).expect("store opens");
        initial
            .create_project(CommandId::new(), project, "Gate lease")
            .expect("project is created");
        drop(initial);
        let store = Store::open(&path).expect("store reopens");
        let RecoveryStart::Lease(lease) = store
            .begin_project_recovery(project)
            .expect("first recovery owns the lease")
        else {
            panic!("new project is not ready");
        };
        let reference = lease.as_ref();
        let in_flight = reference
            .enter(&store, project)
            .expect("recovery Store call starts");
        drop(lease);

        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryInProgress)
        ));
        assert!(reference.enter(&store, project).is_err());
        drop(in_flight);

        let RecoveryStart::Lease(retry) = store
            .begin_project_recovery(project)
            .expect("a dropped recovery lease becomes retryable after calls drain")
        else {
            panic!("abandoned lease must not mark the project ready");
        };
        retry.finish(&store).expect("safe project reopens");
    }

    #[test]
    fn reopening_existing_project_requires_recovery_before_admission() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("recovery-gate.sqlite3");
        let project = ProjectId::new();
        let store = Store::open(&path).expect("store opens");
        store
            .create_project(CommandId::new(), project, "Gate reopen")
            .expect("project is created");
        drop(store);

        let reopened = Store::open(&path).expect("store reopens");
        assert!(matches!(
            reopened.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
        let RecoveryStart::Lease(lease) = reopened
            .begin_project_recovery(project)
            .expect("existing project begins closed")
        else {
            panic!("reopened project must be reconciled");
        };
        lease.finish(&reopened).expect("safe project reopens");
        let permit = reopened
            .begin_project_operation(project)
            .expect("admission follows successful recovery");
        drop(permit);
    }

    #[test]
    fn replayed_project_creation_does_not_reopen_an_abandoned_gate() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store =
            Store::open(directory.path().join("recovery-gate.sqlite3")).expect("store opens");
        let project = ProjectId::new();
        let command = CommandId::new();
        store
            .create_project(command, project, "Gate replay")
            .expect("project is created");
        let permit = store
            .begin_project_operation(project)
            .expect("new project is ready");
        drop(permit);

        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
        store
            .create_project(command, project, "Gate replay")
            .expect("receipt replay succeeds without changing gate state");
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
    }

    #[test]
    fn concurrent_project_creation_and_recovery_leave_project_ready_only_after_create() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store =
            Store::open(directory.path().join("recovery-gate.sqlite3")).expect("store opens");
        let new_project = ProjectId::new();
        let command = CommandId::new();
        let start = std::sync::Arc::new(std::sync::Barrier::new(3));
        let create_store = store.clone();
        let create_start = std::sync::Arc::clone(&start);
        let create = std::thread::spawn(move || {
            create_start.wait();
            create_store.create_project(command, new_project, "Concurrent create")
        });
        let recovery_store = store.clone();
        let recovery_start = std::sync::Arc::clone(&start);
        let recovery = std::thread::spawn(move || {
            recovery_start.wait();
            recovery_store.begin_project_recovery(new_project)
        });

        start.wait();
        create
            .join()
            .expect("create thread completes")
            .expect("project creation succeeds");
        let recovery = recovery.join().expect("recovery thread completes");
        assert!(matches!(
            recovery,
            Err(StoreError::ProjectNotFound) | Ok(RecoveryStart::AlreadyReady)
        ));
        let permit = store
            .begin_project_operation(new_project)
            .expect("serialized creation leaves new project ready");
        drop(permit);
    }

    #[test]
    fn ensure_recovery_does_not_close_a_ready_project_with_live_operations() {
        let (_directory, store, project) = store_with_project();
        let _first_runtime_operation = store
            .begin_project_operation(project)
            .expect("first Runtime operation is admitted");
        assert!(matches!(
            store.begin_project_recovery(project),
            Ok(RecoveryStart::AlreadyReady)
        ));
        let second_runtime_operation = store
            .begin_project_operation(project)
            .expect("concurrent normal admission remains available");
        drop(second_runtime_operation);
    }
}
