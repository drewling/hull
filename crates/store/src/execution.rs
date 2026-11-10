use super::InterruptedRunDecisionLink;
use super::attempt_start::start_attempt_direct_in_transaction;
use super::run_state::execution_source_queue_item_id;
use super::{
    Actor, AggregateId, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, CommitReceipt,
    DomainEvent, ProjectId, QueueItemId, RunContext, RunId, RunState, Store, StoreError, Timestamp,
    append_event, append_event_with_scope, load_run_context, next_aggregate_version,
    parse_attempt_state, parse_id, run_state_text, validate_completed_outcome_attempt_owner,
    validate_run_attempt_owner, validate_run_recovery_owner, validate_run_terminal_owner,
};
use hull_core::{HostRunContext, JournalScope, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Returns the current attempt's persisted source obligation, if the run has one.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run/attempt/owner is not current or persisted data
    /// cannot be read safely.
    pub fn run_source_obligation(
        &self,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<Option<QueueItemId>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_run_attempt_owner(&transaction, run, attempt, owner)?;
            let source_item: Option<Option<String>> = transaction
                .query_row(
                    "SELECT source_queue_item_id FROM runs WHERE id=?1",
                    [run.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let source_item = source_item
                .ok_or(StoreError::InvalidTransition)?
                .map(|item| parse_id(&item))
                .transpose()?;
            transaction.commit()?;
            Ok(source_item)
        })
    }

    /// Persists the immutable authored-source pin and initial run transition.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the task owner is invalid,
    /// the task/project is missing, or persistence fails.
    #[allow(clippy::needless_pass_by_value)]
    pub fn begin_run(&self, context: RunContext) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = context.scope.project();
            let task = context.task;
            let project_text: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(project_text) = project_text else {
                return Err(StoreError::TaskNotFound);
            };
            if parse_id::<ProjectId>(&project_text)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let source_queue_item = execution_source_queue_item_id(
                &transaction,
                task,
                context.owner,
            )?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT context_json FROM runs WHERE id=?1",
                    [context.run.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if existing.is_some() {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,source_queue_item_id) VALUES(?1,?2,?3,?4,'running',?5,?6)",
                params![
                    context.run.to_string(),
                    project.to_string(),
                    task.to_string(),
                    serde_json::to_string(&context)?,
                    context.owner.to_string(),
                    source_queue_item.map(|item| item.to_string()),
                ],
            )?;
            super::routine::occurrence_started(
                &transaction,
                project,
                task,
                context.run,
                Timestamp::now(),
            )?;
            append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(context.run),
                1,
                CommandId::new(),
                Actor::Seat(context.owner),
                DomainEvent::RunTransitioned {
                    run: context.run,
                    state: RunState::Running,
                },
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Persists an initial project-free run for the fixed Hull lead seat.
    ///
    /// Run admission and Host event attribution commit together. This API does not create a
    /// project or task and cannot be used by a project seat.
    ///
    /// # Errors
    /// Returns [`StoreError::WrongOwner`] for any non-lead owner,
    /// [`StoreError::InvalidTransition`] when the run ID already exists, or a
    /// database/serialization error if the transaction cannot be committed.
    #[allow(clippy::needless_pass_by_value)]
    pub fn begin_host_run(
        &self,
        command_id: CommandId,
        context: HostRunContext,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if context.owner != SeatId::HULL_LEAD {
                return Err(StoreError::WrongOwner);
            }
            let existing: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
                [context.run.to_string()],
                |row| row.get(0),
            )?;
            if existing {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "INSERT INTO runs(
                    id,project_id,task_id,context_json,state,owner_seat,
                    source_queue_item_id
                 ) VALUES(?1,NULL,NULL,?2,'running',?3,NULL)",
                rusqlite::params![
                    context.run.to_string(),
                    serde_json::to_string(&context)?,
                    SeatId::HULL_LEAD.to_string(),
                ],
            )?;
            let cursor = append_event_with_scope(
                &transaction,
                JournalScope::Host,
                AggregateId::Run(context.run),
                1,
                command_id,
                Actor::Seat(SeatId::HULL_LEAD),
                DomainEvent::RunTransitioned {
                    run: context.run,
                    state: RunState::Running,
                },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists an approved provider route before the attempt can be dispatched.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run is invalid, the route source is not pinned,
    /// the attempt already exists, or persistence fails.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn start_attempt(
        &self,
        run: RunId,
        attempt: AttemptId,
        route: AttemptRouteSnapshot,
        decision_link: Option<InterruptedRunDecisionLink>,
    ) -> Result<(), StoreError> {
        let command_id = CommandId::new();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            start_attempt_direct_in_transaction(
                &transaction,
                command_id,
                run,
                attempt,
                &route,
                decision_link.as_ref(),
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Applies one legal terminal attempt transition under the current owner owner.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::AttemptNotFound`] for an unknown attempt, or a owner/database error.
    pub fn transition_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.transition_attempt_for_project(
            command_id, run, attempt, state, owner, None, None, false,
        )
    }

    /// Applies a failed attempt transition with a pre-sanitized provider diagnostic.
    ///
    /// The diagnostic is persisted in the attempt transition event. Callers must only pass
    /// ordinary provider error display text, never credentials, headers, or request content.
    ///
    /// # Errors
    /// Returns a [`StoreError`] if the run is missing, the transition is invalid, or persistence fails.
    pub fn fail_attempt_with_detail(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        failure_detail: String,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.transition_attempt_for_project(
            command_id,
            run,
            attempt,
            AttemptState::Failed,
            owner,
            Some(failure_detail),
            None,
            false,
        )
    }

    /// Applies a recovery-owned terminal attempt transition while project admission is closed.
    ///
    /// This is only for the Runtime startup reconciler. It records an existing interrupted
    /// attempt and does not grant ordinary operation admission.
    ///
    /// # Errors
    ///
    /// Returns a recovery-lease error when no live recovery is registered for the project, or the
    /// same transition, owner, and persistence errors as [`Store::transition_attempt`].
    #[doc(hidden)]
    #[allow(
        clippy::too_many_arguments,
        reason = "This recovery-only transition keeps the existing persisted receipt and owner inputs explicit."
    )]
    pub fn transition_attempt_during_recovery(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        if state != AttemptState::Interrupted {
            return Err(StoreError::InvalidTransition);
        }
        self.ensure_run_exists(run)?;
        self.transition_attempt_for_project(
            command_id,
            run,
            attempt,
            state,
            owner,
            None,
            Some(project),
            true,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "This shared transition helper keeps the authorization mode and durable transition inputs explicit."
    )]
    fn transition_attempt_for_project(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        owner: SeatId,
        failure_detail: Option<String>,
        expected_project: Option<ProjectId>,
        recovery_authorized: bool,
    ) -> Result<CommitReceipt, StoreError> {
        if failure_detail.is_some() && state != AttemptState::Failed {
            return Err(StoreError::InvalidTransition);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if recovery_authorized {
                let _ = validate_run_recovery_owner(&transaction, run, Some(attempt), owner)?;
            } else {
                match validate_run_attempt_owner(&transaction, run, attempt, owner) {
                    Ok(_) => {}
                    Err(StoreError::WrongOwner) if state != AttemptState::Running => {
                        let _ = validate_completed_outcome_attempt_owner(
                            &transaction,
                            run,
                            attempt,
                            owner,
                        )?;
                    }
                    Err(error) => return Err(error),
                }
            }
            let context = load_run_context(&transaction, run)?;
            if expected_project.is_some_and(|project| project != context.scope.project()) {
                return Err(StoreError::ProjectNotFound);
            }
            let current: Option<(String, String)> = transaction
                .query_row(
                    "SELECT state,owner_seat FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(StoreError::AttemptNotFound);
            };
            let authorized_attempt = parse_id::<hull_core::SeatId>(&current.1)? == owner;
            if !authorized_attempt
                || parse_attempt_state(&current.0)? != AttemptState::Running
                || state == AttemptState::Running
            {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "UPDATE attempts SET state=?3 WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![run.to_string(), attempt.to_string(), super::attempt_state_text(state)],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(attempt),
                next_aggregate_version(&transaction, "attempt", &attempt.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::AttemptTransitioned {
                    run,
                    attempt,
                    state,
                    failure_detail,
                },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically cancels a running run and its active attempt.
    ///
    /// The run owner and the persisted attempt owner must both match. The
    /// transaction emits `RunTransitioned` before `AttemptTransitioned`; callers should signal
    /// cancellation only after this method commits. Dispatched effects are not settled here.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] unless both the run and attempt are running,
    /// [`StoreError::AttemptNotFound`] for an unknown attempt, or a owner/database error.
    pub fn cancel_run_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let closed_source = super::run_state::validate_cancel_run_attempt_owner(
                &transaction, run, attempt, owner,
            )?;
            let attempt_row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT state,owner_seat FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((attempt_state, owner_seat)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            if parse_id::<hull_core::SeatId>(&owner_seat)? != owner
                || parse_attempt_state(&attempt_state)? != AttemptState::Running
            {
                return Err(StoreError::InvalidTransition);
            }
            if closed_source {
                let another_running_attempt: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id!=?2 AND state='running')",
                    params![run.to_string(), attempt.to_string()],
                    |row| row.get(0),
                )?;
                if another_running_attempt {
                    return Err(StoreError::InvalidTransition);
                }
            }

            let context = load_run_context(&transaction, run)?;
            transaction.execute(
                "UPDATE runs SET state='cancelled',current_attempt_id=NULL WHERE id=?1 AND state='running'",
                [run.to_string()],
            )?;
            append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::RunTransitioned {
                    run,
                    state: RunState::Cancelled,
                },
            )?;
            transaction.execute(
                "UPDATE attempts SET state='cancelled' WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![run.to_string(), attempt.to_string()],
            )?;
            let attempt_cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(attempt),
                next_aggregate_version(&transaction, "attempt", &attempt.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::AttemptTransitioned {
                    run,
                    attempt,
                    state: AttemptState::Cancelled,
                    failure_detail: None,
                },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(attempt_cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Applies a terminal run transition under the current owner owner.
    ///
    /// Cancelling is rejected while any attempt is running. Use
    /// [`Store::cancel_run_attempt`] to atomically cancel a run with its active attempt.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::RunNotFound`] for an unknown run, or a owner/database error.
    pub fn transition_run(
        &self,
        command_id: CommandId,
        run: RunId,
        state: RunState,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.transition_run_for_project(command_id, run, state, owner, None, false)
    }

    /// Applies a recovery-owned terminal run transition while project admission is closed.
    ///
    /// This is only for Runtime startup reconciliation after the corresponding attempt has been
    /// durably interrupted. It does not grant ordinary operation admission.
    ///
    /// # Errors
    ///
    /// Returns a recovery-lease error when no live recovery is registered for the project, or the
    /// same transition, owner, and persistence errors as [`Store::transition_run`].
    #[doc(hidden)]
    pub fn transition_run_during_recovery(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        state: RunState,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        if state != RunState::Interrupted {
            return Err(StoreError::InvalidTransition);
        }
        self.ensure_run_exists(run)?;
        self.transition_run_for_project(command_id, run, state, owner, Some(project), true)
    }

    fn transition_run_for_project(
        &self,
        command_id: CommandId,
        run: RunId,
        state: RunState,
        owner: SeatId,
        expected_project: Option<ProjectId>,
        recovery_authorized: bool,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let handed_off_source = if recovery_authorized {
                let _ = validate_run_recovery_owner(&transaction, run, None, owner)?;
                false
            } else {
                validate_run_terminal_owner(&transaction, run, owner)?.1
            };
            if matches!(state, RunState::Running) {
                return Err(StoreError::InvalidTransition);
            }
            if handed_off_source {
                let has_running_attempt: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                if has_running_attempt {
                    return Err(StoreError::InvalidTransition);
                }
            }
            if state == RunState::Interrupted {
                let has_running_attempt: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                let has_unsettled_effect: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                if has_running_attempt || has_unsettled_effect {
                    return Err(StoreError::InvalidTransition);
                }
            }
            let context = load_run_context(&transaction, run)?;
            if expected_project.is_some_and(|project| project != context.scope.project()) {
                return Err(StoreError::ProjectNotFound);
            }
            if state == RunState::Cancelled {
                let has_running_attempt: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                if has_running_attempt {
                    return Err(StoreError::InvalidTransition);
                }
            }
            if state == RunState::Interrupted {
                transaction.execute(
                    "UPDATE runs SET state=?2 WHERE id=?1 AND state='running'",
                    params![run.to_string(), run_state_text(state)],
                )?;
            } else {
                transaction.execute(
                    "UPDATE runs SET state=?2,current_attempt_id=NULL WHERE id=?1 AND state='running'",
                    params![run.to_string(), run_state_text(state)],
                )?;
            }
            super::routine::occurrence_run_transition(
                &transaction,
                context.scope.project(),
                run,
                state,
                Timestamp::now(),
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::RunTransitioned { run, state },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

impl Store {
    pub(super) fn ensure_run_exists(&self, run: RunId) -> Result<(), StoreError> {
        let exists = self.with_connection(|connection| {
            let exists = connection
                .query_row("SELECT 1 FROM runs WHERE id=?1", [run.to_string()], |_| {
                    Ok(())
                })
                .optional()?
                .is_some();
            Ok(exists)
        })?;
        if exists {
            Ok(())
        } else {
            Err(StoreError::RunNotFound)
        }
    }
}

pub(crate) fn validate_run_project(
    transaction: &rusqlite::Transaction<'_>,
    run: RunId,
    project: ProjectId,
) -> Result<(), StoreError> {
    let project_text: Option<String> = transaction
        .query_row(
            "SELECT project_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(project_text) = project_text else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&project_text)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    Ok(())
}
