use super::{
    AttemptAdmission, AttemptId, AttemptRouteSnapshot, CommitReceipt, GenerateAdmission,
    GeneratePayloadHashV1, InterruptedRunDecisionLink, OwnerFence, ProjectOperationRef, RunId,
    Store, StoreError, TransactionBehavior, load_run_context, parse_id, payload_hash,
    replay_receipt, start_attempt_in_transaction, validate_run_owner_fence_for_attempt_start,
};
use hull_core::CommandId;
use rusqlite::params;

fn retry_receipt_hash(
    payload: &GeneratePayloadHashV1,
    pin: Option<&InterruptedRunDecisionLink>,
    dispatch_tracking: bool,
) -> Result<hull_core::ContentHash, StoreError> {
    match pin {
        Some(pin) if dispatch_tracking => payload_hash(
            "runtime.retry_decision.dispatch_tracked.v1",
            &(payload, pin),
        ),
        Some(pin) => payload_hash("runtime.retry_decision.v1", &(payload, pin)),
        None if dispatch_tracking => payload_hash("runtime.generate.dispatch_tracked.v1", payload),
        None => payload_hash("runtime.generate.v1", payload),
    }
}

impl Store {
    /// Atomically admits a fresh Generate command as a retry of an interrupted run.
    ///
    /// The caller must acquire a fresh owner generation first. The retry command is recorded with
    /// the external Generate payload hash and its own `(run, attempt)` association, so it cannot
    /// conflict with the original Generate command or a `start_attempt` receipt.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] when the command ID is already bound to a
    /// different payload, [`StoreError::InvalidTransition`] if the run is not retryable, or a
    /// fence/database error if the retry cannot be committed.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_interrupted_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.admit_interrupted_generate_pinned(
            command_id,
            external_payload_hash,
            run,
            attempt,
            route,
            fence,
            operation,
            None,
            false,
        )
    }

    /// Atomically admits a Runtime-instrumented retry of an interrupted run.
    ///
    /// This creates the attempt with `not_dispatched` in the admission transaction. Runtime must
    /// durably mark possible dispatch before every provider stream. Generic callers should use
    /// [`Self::admit_interrupted_generate`], which leaves certainty unknown.
    ///
    /// # Errors
    /// Returns the same command, run-state, owner-fence, route, and persistence errors as
    /// [`Self::admit_interrupted_generate`].
    #[allow(clippy::too_many_arguments)]
    pub fn admit_interrupted_generate_with_dispatch_tracking(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.admit_interrupted_generate_pinned(
            command_id,
            external_payload_hash,
            run,
            attempt,
            route,
            fence,
            operation,
            None,
            true,
        )
    }

    /// Retries only the exact interrupted attempt associated with the supplied decision pin.
    ///
    /// The complete immutable pin is bound to the command receipt. Replays precede current-stop
    /// validation; first admission validates the pin and starts the attempt in one transaction.
    ///
    /// # Errors
    /// Returns a payload conflict for changed replay inputs, or an invalid transition for a stale
    /// or mismatched decision pin. Fence and database errors are returned unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_interrupted_generate_for_decision(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        pin: &InterruptedRunDecisionLink,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.admit_interrupted_generate_pinned(
            command_id,
            external_payload_hash,
            pin.run,
            attempt,
            route,
            fence,
            operation,
            Some(pin),
            false,
        )
    }

    /// Decision-pinned interrupted retry for Runtime's dispatch-instrumented provider path.
    ///
    /// # Errors
    /// Returns the same decision-pin, command, run-state, owner-fence, and persistence errors as
    /// [`Self::admit_interrupted_generate_for_decision`].
    #[allow(clippy::too_many_arguments)]
    pub fn admit_interrupted_generate_for_decision_with_dispatch_tracking(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        pin: &InterruptedRunDecisionLink,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.admit_interrupted_generate_pinned(
            command_id,
            external_payload_hash,
            pin.run,
            attempt,
            route,
            fence,
            operation,
            Some(pin),
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn admit_interrupted_generate_pinned(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
        pin: Option<&InterruptedRunDecisionLink>,
        dispatch_tracking: bool,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, run)?;
        let receipt_hash = retry_receipt_hash(external_payload_hash, pin, dispatch_tracking)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::execution::validate_operation_run(&transaction, run, operation.project())?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &receipt_hash)?
            {
                let (stored_run, stored_attempt): (String, String) = transaction.query_row(
                    "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if parse_id::<RunId>(&stored_run)? != run
                    || parse_id::<AttemptId>(&stored_attempt)? != attempt
                {
                    return Err(StoreError::CommandPayloadConflict);
                }
                transaction.commit()?;
                return Ok(receipt);
            }

            if let Some(expected) = pin
                && crate::decision::load_current_link(
                    &transaction,
                    operation.project(),
                    expected.decision,
                )?
                .as_ref()
                    != Some(expected)
            {
                return Err(StoreError::InvalidTransition);
            }
            let (_, retrying_interrupted_run) =
                validate_run_owner_fence_for_attempt_start(&transaction, run, fence)?;
            if !retrying_interrupted_run {
                return Err(StoreError::InvalidTransition);
            }
            let (receipt, _) = start_attempt_in_transaction(
                &transaction,
                command_id,
                run,
                attempt,
                route,
                AttemptAdmission {
                    fence,
                    initial_dispatch_certainty: dispatch_tracking.then_some("not_dispatched"),
                },
                &receipt_hash,
            )?;
            transaction.execute(
                "INSERT INTO generate_admissions(command_id,run_id,attempt_id) VALUES(?1,?2,?3)",
                params![command_id.to_string(), run.to_string(), attempt.to_string()],
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Looks up an already admitted Generate command without changing durable state.
    ///
    /// This read-only fast path lets Runtime return an exact persisted replay before consulting
    /// current provider configuration. A first admission still must use [`Self::admit_generate`],
    /// which repeats the receipt check inside its immediate write transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if `command_id` is already bound to a
    /// different operation or payload, or a typed database/record error if the receipt is corrupt.
    pub fn replay_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        self.replay_generate_pinned(command_id, external_payload_hash, None, false)
    }

    /// Looks up an exact dispatch-instrumented Generate replay before provider configuration.
    ///
    /// This uses the tracked receipt domain written by
    /// [`Self::admit_interrupted_generate_with_dispatch_tracking`]. Generic replay remains bound
    /// to its original receipt domain and cannot cross-replay this command.
    ///
    /// # Errors
    /// Returns [`StoreError::CommandPayloadConflict`] if the command belongs to another mode or
    /// payload, or a database/record error if the receipt is corrupt.
    pub fn replay_generate_with_dispatch_tracking(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        self.replay_generate_pinned(command_id, external_payload_hash, None, true)
    }

    /// Replays an exact decision retry before inspecting current stop or provider configuration.
    ///
    /// # Errors
    /// Returns a command payload conflict when any pin field or payload differs from the receipt,
    /// or a database/record error if persisted replay data cannot be read.
    pub fn replay_generate_for_decision(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        pin: &InterruptedRunDecisionLink,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        self.replay_generate_pinned(command_id, external_payload_hash, Some(pin), false)
    }

    /// Replays an exact dispatch-instrumented decision retry before current configuration checks.
    ///
    /// # Errors
    /// Returns a command payload conflict when the receipt mode, pin, or payload differs, or a
    /// database/record error if persisted replay data cannot be read.
    pub fn replay_generate_for_decision_with_dispatch_tracking(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        pin: &InterruptedRunDecisionLink,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        self.replay_generate_pinned(command_id, external_payload_hash, Some(pin), true)
    }

    fn replay_generate_pinned(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        pin: Option<&InterruptedRunDecisionLink>,
        dispatch_tracking: bool,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        let receipt_hash = retry_receipt_hash(external_payload_hash, pin, dispatch_tracking)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &receipt_hash)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let (run, attempt): (String, String) = transaction.query_row(
                "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                [command_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let context = load_run_context(&transaction, parse_id::<RunId>(&run)?)?;
            transaction.commit()?;
            Ok(Some(GenerateAdmission {
                receipt,
                context,
                attempt: parse_id::<AttemptId>(&attempt)?,
                newly_admitted: false,
            }))
        })
    }
}
