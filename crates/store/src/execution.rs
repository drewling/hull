use super::run_state::execution_source_queue_item_id;
use super::{
    Actor, AggregateId, AttemptAdmission, AttemptId, AttemptRecord, AttemptRouteSnapshot,
    AttemptState, CommandId, CommitReceipt, DomainEvent, Generation, OwnerFence, ProjectId,
    QueueItemId, RecoverySnapshot, RunContext, RunId, RunRecord, RunState, Store, StoreError,
    Timestamp, append_event, append_event_with_scope, current_cursor, load_run_context,
    load_unsettled_effects, next_aggregate_version, parse_attempt_state, parse_id, parse_run_state,
    payload_hash, replay_receipt, run_state_text, save_receipt, start_attempt_in_transaction,
    validate_completed_outcome_attempt_fence, validate_fence, validate_run_attempt_fence,
    validate_run_recovery_fence, validate_run_terminal_fence,
};
use hull_core::{HostRunContext, JournalScope, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Returns the current attempt's persisted source obligation, if the run has one.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run/attempt/fence is not current or persisted data
    /// cannot be read safely.
    pub fn run_source_obligation(
        &self,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
    ) -> Result<Option<QueueItemId>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_run_attempt_fence(&transaction, run, attempt, fence)?;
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
    /// Returns a typed store error if the command conflicts, the fence or task owner is invalid,
    /// the task/project is missing, or persistence fails.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The owned run command is hashed and persisted as one immutable admission receipt input."
    )]
    pub fn begin_run(
        &self,
        command_id: CommandId,
        context: RunContext,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("begin_run", &context)?;
        let receipt = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, context.owner)?;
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
            super::seat_view::ensure_automatic_admission(
                &transaction,
                project,
                context.owner.seat,
                Timestamp::now(),
            )?;
            let human_control_revision = super::current_human_control_revision(
                &transaction,
                project,
                context.owner.seat,
            )?;
            let source_queue_item = execution_source_queue_item_id(
                &transaction,
                task,
                context.owner.seat,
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
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation,source_queue_item_id,human_control_revision) VALUES(?1,?2,?3,?4,'running',?5,?6,?7,?8)",
                params![
                    context.run.to_string(),
                    project.to_string(),
                    task.to_string(),
                    serde_json::to_string(&context)?,
                    context.owner.seat.to_string(),
                    i64::try_from(context.owner.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    source_queue_item.map(|item| item.to_string()),
                    i64::try_from(human_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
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
                command_id,
                Actor::Seat(context.owner.seat),
                DomainEvent::RunTransitioned {
                    run: context.run,
                    state: RunState::Running,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(current_cursor(&transaction)?),
                last_cursor: Some(current_cursor(&transaction)?),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })?;
        Ok(receipt)
    }

    /// Persists an initial project-free run for the fixed Hull lead seat.
    ///
    /// Run admission, Host event attribution, and the replay receipt commit together. This API
    /// does not create a project or task and cannot be used by a project seat.
    ///
    /// # Errors
    /// Returns [`StoreError::WrongOwner`] for any non-lead fence, [`StoreError::StaleFence`] for
    /// an expired fence, [`StoreError::InvalidTransition`] when the run ID already exists, or a
    /// database/serialization error if the transaction cannot be committed.
    #[allow(clippy::needless_pass_by_value)]
    pub fn begin_host_run(
        &self,
        command_id: CommandId,
        context: HostRunContext,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("begin_host_run", &context)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if context.owner.seat != SeatId::HULL_LEAD {
                return Err(StoreError::WrongOwner);
            }
            super::lifecycle::validate_hull_lead_seat(&transaction)?;
            validate_fence(&transaction, context.owner)?;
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
                    id,project_id,task_id,context_json,state,owner_seat,owner_generation,
                    source_queue_item_id
                 ) VALUES(?1,NULL,NULL,?2,'running',?3,?4,NULL)",
                rusqlite::params![
                    context.run.to_string(),
                    serde_json::to_string(&context)?,
                    SeatId::HULL_LEAD.to_string(),
                    i64::try_from(context.owner.generation.get()).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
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
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Loads a persisted project-free run after validating its Host-only row and fixed lead owner.
    ///
    /// # Errors
    /// Returns [`StoreError::RunNotFound`] if the run does not exist and
    /// [`StoreError::MalformedRecord`] if the row is not a valid fixed-lead Host run.
    pub fn load_host_run_context(&self, run: RunId) -> Result<HostRunContext, StoreError> {
        type HostRunRow = (
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            i64,
            String,
        );

        self.with_connection(|connection| {
            let row: Option<HostRunRow> = connection
                .query_row(
                    "SELECT project_id,task_id,source_queue_item_id,owner_seat,
                            owner_generation,context_json
                     FROM runs WHERE id=?1",
                    [run.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((project, task, source_item, owner_seat, owner_generation, context_json)) =
                row
            else {
                return Err(StoreError::RunNotFound);
            };
            let context: HostRunContext = serde_json::from_str(&context_json)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let owner_seat = parse_id::<SeatId>(&owner_seat)?;
            let owner_generation = Generation::new(
                u64::try_from(owner_generation)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            )
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if project.is_some()
                || task.is_some()
                || source_item.is_some()
                || context.run != run
                || context.owner.seat != SeatId::HULL_LEAD
                || owner_seat != SeatId::HULL_LEAD
                || context.owner.seat != owner_seat
                || context.owner.generation != owner_generation
            {
                return Err(StoreError::MalformedRecord);
            }
            Ok(context)
        })
    }

    /// Persists an approved provider route before the attempt can be dispatched.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run/fence is invalid, the route source is not pinned,
    /// the attempt already exists, or persistence fails.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "Attempt admission, ownership fence, event, receipt, and replay checks share one atomic transaction."
    )]
    pub fn start_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        route: AttemptRouteSnapshot,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.start_attempt_with_initial_dispatch_certainty(
            command_id, run, attempt, &route, fence, None,
        )
    }

    /// Starts an attempt whose provider dispatch is instrumented by Runtime.
    ///
    /// The `not_dispatched` fact is inserted in the same transaction as the attempt. Runtime must
    /// use this only when it will durably mark possible dispatch before every provider invocation.
    /// Generic and legacy callers must keep using [`Self::start_attempt`], which leaves certainty
    /// unknown and therefore cannot authorize same-run continuation.
    ///
    /// # Errors
    /// Returns the same run, owner-fence, route, replay, and persistence errors as
    /// [`Self::start_attempt`].
    #[allow(clippy::needless_pass_by_value)]
    pub fn start_attempt_with_dispatch_tracking(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        route: AttemptRouteSnapshot,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.start_attempt_with_initial_dispatch_certainty(
            command_id,
            run,
            attempt,
            &route,
            fence,
            Some("not_dispatched"),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_attempt_with_initial_dispatch_certainty(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
        initial_dispatch_certainty: Option<&'static str>,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        let replay_domain = if initial_dispatch_certainty.is_some() {
            "start_attempt.dispatch_tracked.v1"
        } else {
            "start_attempt"
        };
        let payload_hash = payload_hash(replay_domain, &(run, attempt, &route, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let (receipt, _) = start_attempt_in_transaction(
                &transaction,
                command_id,
                run,
                attempt,
                route,
                AttemptAdmission {
                    fence,
                    initial_dispatch_certainty,
                },
                &payload_hash,
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Applies one legal terminal attempt transition under the current owner fence.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::AttemptNotFound`] for an unknown attempt, or a fence/database error.
    pub fn transition_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.transition_attempt_for_project(
            command_id, run, attempt, state, fence, None, None, false,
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
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.transition_attempt_for_project(
            command_id,
            run,
            attempt,
            AttemptState::Failed,
            fence,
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
    /// same transition, fence, and persistence errors as [`Store::transition_attempt`].
    #[doc(hidden)]
    #[allow(
        clippy::too_many_arguments,
        reason = "This recovery-only transition keeps the existing persisted receipt and fence inputs explicit."
    )]
    pub fn transition_attempt_during_recovery(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        fence: OwnerFence,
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
            fence,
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
        fence: OwnerFence,
        failure_detail: Option<String>,
        expected_project: Option<ProjectId>,
        recovery_authorized: bool,
    ) -> Result<CommitReceipt, StoreError> {
        if failure_detail.is_some() && state != AttemptState::Failed {
            return Err(StoreError::InvalidTransition);
        }
        let payload_hash = match &failure_detail {
            Some(detail) => {
                payload_hash("fail_attempt_with_detail", &(run, attempt, detail, fence))?
            }
            None => payload_hash("transition_attempt", &(run, attempt, state, fence))?,
        };
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if recovery_authorized {
                let _ = validate_run_recovery_fence(&transaction, run, Some(attempt), fence)?;
            } else {
                match validate_run_attempt_fence(&transaction, run, attempt, fence) {
                    Ok(_) => {}
                    Err(StoreError::WrongOwner) if state != AttemptState::Running => {
                        let _ = validate_completed_outcome_attempt_fence(
                            &transaction,
                            run,
                            attempt,
                            fence,
                        )?;
                    }
                    Err(error) => return Err(error),
                }
            }
            let context = load_run_context(&transaction, run)?;
            if expected_project.is_some_and(|project| project != context.scope.project()) {
                return Err(StoreError::ProjectNotFound);
            }
            let current: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(StoreError::AttemptNotFound);
            };
            let attempt_fence = OwnerFence::new(
                parse_id(&current.1)?,
                Generation::new(
                    u64::try_from(current.2)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                )
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            );
            let authorized_attempt = if recovery_authorized {
                attempt_fence.seat == fence.seat
            } else {
                attempt_fence == fence
            };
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
                Actor::Seat(fence.seat),
                DomainEvent::AttemptTransitioned {
                    run,
                    attempt,
                    state,
                    failure_detail,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically cancels a running run and its active attempt.
    ///
    /// The receipt is checked before state or fence validation so retries return the original
    /// result. The run-owner fence and the persisted attempt-owner fence must both match. The
    /// transaction emits `RunTransitioned` before `AttemptTransitioned`; callers should signal
    /// cancellation only after this method commits. Dispatched effects are not settled here.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] unless both the run and attempt are running,
    /// [`StoreError::AttemptNotFound`] for an unknown attempt, or a fence/database error.
    pub fn cancel_run_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        let payload_hash = payload_hash("cancel_run_attempt", &(run, attempt, fence))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let closed_source = super::run_state::validate_cancel_run_attempt_fence(
                &transaction, run, attempt, fence,
            )?;
            let attempt_row: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((attempt_state, owner_seat, owner_generation)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            let attempt_fence = OwnerFence::new(
                parse_id(&owner_seat)?,
                Generation::new(
                    u64::try_from(owner_generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                )
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            );
            if attempt_fence != fence || parse_attempt_state(&attempt_state)? != AttemptState::Running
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
            let run_cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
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
                Actor::Seat(fence.seat),
                DomainEvent::AttemptTransitioned {
                    run,
                    attempt,
                    state: AttemptState::Cancelled,
                    failure_detail: None,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(run_cursor),
                last_cursor: Some(attempt_cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Applies a terminal run transition under the current owner fence.
    ///
    /// Cancelling is rejected while any attempt is running. Use
    /// [`Store::cancel_run_attempt`] to atomically cancel a run with its active attempt.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::RunNotFound`] for an unknown run, or a fence/database error.
    pub fn transition_run(
        &self,
        command_id: CommandId,
        run: RunId,
        state: RunState,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        self.transition_run_for_project(command_id, run, state, fence, None, false)
    }

    /// Applies a recovery-owned terminal run transition while project admission is closed.
    ///
    /// This is only for Runtime startup reconciliation after the corresponding attempt has been
    /// durably interrupted. It does not grant ordinary operation admission.
    ///
    /// # Errors
    ///
    /// Returns a recovery-lease error when no live recovery is registered for the project, or the
    /// same transition, fence, and persistence errors as [`Store::transition_run`].
    #[doc(hidden)]
    pub fn transition_run_during_recovery(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        state: RunState,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        if state != RunState::Interrupted {
            return Err(StoreError::InvalidTransition);
        }
        self.ensure_run_exists(run)?;
        self.transition_run_for_project(command_id, run, state, fence, Some(project), true)
    }

    fn transition_run_for_project(
        &self,
        command_id: CommandId,
        run: RunId,
        state: RunState,
        fence: OwnerFence,
        expected_project: Option<ProjectId>,
        recovery_authorized: bool,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("transition_run", &(run, state, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let handed_off_source = if recovery_authorized {
                let _ = validate_run_recovery_fence(&transaction, run, None, fence)?;
                false
            } else {
                validate_run_terminal_fence(&transaction, run, fence)?.1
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
                Actor::Seat(fence.seat),
                DomainEvent::RunTransitioned { run, state },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns a bounded, single-transaction view of active runs and unresolved effects.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] if the snapshot exceeds the safety bound, or a
    /// database/serialization error if persisted data cannot be read.
    #[allow(
        clippy::too_many_lines,
        reason = "The recovery query decodes runs, attempts, and unsettled effects from one coherent snapshot."
    )]
    pub fn recovery_snapshot(&self, project: ProjectId) -> Result<RecoverySnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let runs = {
                let mut statement = transaction.prepare(
                    "SELECT context_json,state
                     FROM runs WHERE project_id=?1 AND state IN ('running','interrupted') ORDER BY rowid LIMIT 10001",
                )?;
                let rows = statement.query_map([project.to_string()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut runs = Vec::new();
                for row in rows {
                    let (context, state) = row?;
                    let context: RunContext = serde_json::from_str(&context)?;
                    let state = parse_run_state(&state)?;
                    runs.push(RunRecord { context, state });
                }
                runs
            };
            if runs.len() > 10_000 {
                return Err(StoreError::LimitExceeded);
            }
            let run_ids = runs.iter().map(|record| record.context.run).collect::<Vec<_>>();
            let mut attempts = Vec::new();
            let mut effects = Vec::new();
            for run in run_ids {
                let attempt_records = {
                    let mut statement = transaction.prepare(
                        "SELECT attempt_id,state,route_json,owner_seat,owner_generation FROM attempts WHERE run_id=?1 ORDER BY rowid LIMIT 10001",
                    )?;
                    let rows = statement.query_map([run.to_string()], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, i64>(4)?))
                    })?;
                    let mut items = Vec::new();
                    for row in rows {
                        let (attempt, state, route, seat, generation) = row?;
                        items.push(AttemptRecord {
                            run,
                            attempt: parse_id(&attempt)?,
                            state: parse_attempt_state(&state)?,
                            route: serde_json::from_str(&route)?,
                            owner: OwnerFence::new(
                                parse_id(&seat)?,
                                Generation::new(u64::try_from(generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?)
                                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                            ),
                        });
                    }
                    items
                };
                if attempt_records.len() > 10_000 {
                    return Err(StoreError::LimitExceeded);
                }
                attempts.extend(attempt_records);
                let effect_records =
                    load_unsettled_effects(&transaction, run, 10_000usize.saturating_sub(effects.len()))?;
                if effect_records.len() > 10_000 {
                    return Err(StoreError::LimitExceeded);
                }
                effects.extend(effect_records);
            }
            let terminal_effect_runs = {
                let mut statement = transaction.prepare(
                    "SELECT DISTINCT r.id FROM runs r JOIN effects e ON e.run_id=r.id WHERE r.project_id=?1 AND r.state!='running' AND e.state IN ('intent','dispatched','unknown') ORDER BY r.rowid LIMIT 10001",
                )?;
                let rows = statement.query_map([project.to_string()], |row| row.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            if terminal_effect_runs.len() > 10_000 {
                return Err(StoreError::LimitExceeded);
            }
            for run in terminal_effect_runs {
                let run = parse_id::<RunId>(&run)?;
                let remaining = 10_000usize.saturating_sub(effects.len());
                effects.extend(load_unsettled_effects(&transaction, run, remaining)?);
                if effects.len() > 10_000 {
                    return Err(StoreError::LimitExceeded);
                }
            }
            transaction.commit()?;
            Ok(RecoverySnapshot { project, cursor, runs, attempts, effects })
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
