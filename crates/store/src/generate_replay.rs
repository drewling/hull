use super::{
    AttemptId, AttemptRouteSnapshot, CommitReceipt, GenerateAdmission, GeneratePayloadHashV1,
    OwnerFence, ProjectOperationRef, RunId, Store, StoreError, TransactionBehavior,
    load_run_context, parse_id, payload_hash, replay_receipt, start_attempt_in_transaction,
    validate_run_owner_fence_for_attempt_start,
};
use hull_core::CommandId;
use rusqlite::params;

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
        let _operation_use = operation.enter_run(self, run)?;
        let receipt_hash = payload_hash("runtime.generate.v1", external_payload_hash)?;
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
                fence,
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
        let receipt_hash = payload_hash("runtime.generate.v1", external_payload_hash)?;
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
