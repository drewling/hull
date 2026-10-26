use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, CommandId, CommitReceipt,
    ContentHash, ControlHolderId, Deserialize, DomainEvent, EventCursor, Generation,
    OptionalExtension, ProjectId, RunId, Scope, SeatId, Serialize, Store, StoreError, TaskId,
    Timestamp, Transaction, TransactionBehavior, UsageRecord, UsageStatus, append_event,
    is_unexpired, params, parse_id, parse_seat_lifecycle_state, parse_timestamp, payload_hash,
    replay_receipt, save_receipt,
};
use hull_core::{
    CacheWriteDetails, CostAmount, DeliveryGuardState, DeliveryPolicy, ExecutionState,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, HeldDeliveryRecord,
    HeldDeliveryRetirementReason, HeldDeliverySource, LastActivity, QuiescenceState, SeatAttention,
    SeatControlOutcome, SeatControlReason, SeatDeliveryControl, SeatTaskSummary, SeatUsage,
    SeatView, SeatViewSnapshot, TokenUsage, TranscriptCursor, TranscriptPage, TranscriptRecord,
    UsageCoverage, ViewAvailability,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SEAT_VIEW_LIMIT: usize = 500;
const MAX_HELD_DELIVERY_PAGE_LIMIT: usize = 100;
const MAX_TRANSCRIPT_PAGE_LIMIT: usize = 100;
const MAX_TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;

/// Stable result of ensuring an eligible native seat for a Start request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnsureNativeSeatReceipt {
    pub command_id: CommandId,
    pub seat: SeatId,
    pub created: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct StoredNativeSeatReceipt {
    command_id: CommandId,
    first_cursor: Option<EventCursor>,
    last_cursor: Option<EventCursor>,
    task: Option<TaskId>,
    queue_item: Option<hull_core::QueueItemId>,
    seat: SeatId,
    created: bool,
}

/// Input for a receipt-backed, project-scoped native seat selection or creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnsureNativeSeatInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    /// Frozen candidate ID used only if no eligible seat is available.
    pub candidate: SeatId,
    /// Set only when the user explicitly chose a seat. Auto mode must pass `None`.
    pub explicitly_selected: Option<SeatId>,
    /// Cursor of the complete roster used for advisory selection.
    pub expected_cursor: EventCursor,
}

type SeatControlSessionRow = (
    String,
    Option<i64>,
    i64,
    String,
    String,
    String,
    Option<String>,
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldDeliveryInput {
    pub id: HeldDeliveryId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub expected_generation: Option<Generation>,
    pub source: HeldDeliverySource,
    pub payload: ArtifactRef,
    pub reason: HeldDeliveryReason,
    pub expected_control_revision: u64,
}

/// Immutable message artifact and expected control pins for one user-initiated seat message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatMessageAdmissionInput {
    pub delivery: HeldDeliveryId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub source: HeldDeliverySource,
    pub payload: ArtifactRef,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RetireHeldDeliveryInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub delivery: HeldDeliveryId,
    pub expected_revision: u64,
    pub actor: Actor,
    pub reason: HeldDeliveryRetirementReason,
}

/// Admission preconditions for explicitly submitting one held artifact as a new Generate.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldGenerateAdmission {
    pub project: ProjectId,
    pub seat: SeatId,
    pub delivery: hull_core::HeldDeliveryId,
    pub expected_delivery_revision: u64,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    /// Exact immutable artifact reference covered by the Generate command hash.
    pub payload: ArtifactRef,
    pub actor: Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RequestSeatControlInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
    pub holder: ControlHolderId,
    pub runtime_epoch: CommandId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AcquireSeatControlInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub request: CommandId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
    pub holder: ControlHolderId,
    pub runtime_epoch: CommandId,
    pub lease_hash: ContentHash,
    /// Runtime-observed drain state captured after the durable guard was paused. Store still
    /// checks persisted runs/effects in this transaction; this additional bit prevents a local
    /// provider/tool finalizer from being mistaken for quiescence after its durable row settles.
    pub runtime_quiescent: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UpdateSeatControlOutcomeInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub request: CommandId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
    pub holder: ControlHolderId,
    pub runtime_epoch: CommandId,
    pub outcome: SeatControlOutcome,
    pub reason: Option<SeatControlReason>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReleaseSeatControlInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub request: CommandId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
    pub holder: ControlHolderId,
    pub runtime_epoch: CommandId,
    pub lease_hash: ContentHash,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatControlStatus {
    pub command_id: CommandId,
    pub receipt: super::CommitReceipt,
    pub request: CommandId,
    pub outcome: SeatControlOutcome,
    pub control_revision: u64,
    pub reason: Option<SeatControlReason>,
}

/// Store result for takeover acquisition. `lease_valid` is true only when the caller's supplied
/// digest matches the currently acquired lease, so a replay after Runtime restart returns its
/// receipt without resurrecting the process-local capability.
pub struct AcquireSeatControlResult {
    pub status: SeatControlStatus,
    pub lease_valid: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldDeliveryCursor {
    project: ProjectId,
    seat: SeatId,
    after_sequence: i64,
    snapshot_sequence: i64,
    snapshot_event_cursor: EventCursor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldDeliveryPage {
    pub project: ProjectId,
    pub seat: SeatId,
    pub cursor: EventCursor,
    pub records: Vec<HeldDeliveryRecord>,
    pub next_cursor: Option<HeldDeliveryCursor>,
}

impl Store {
    /// Persists the delivery guard before a Runtime takeover checks for quiescence.
    ///
    /// The operation is replay-first and atomically changes the desired policy to `Paused` while
    /// recording a pending request. It does not grant an input lease or imply that active work has
    /// drained.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, the seat/generation or
    /// control revision is stale, or the database cannot persist the policy and event atomically.
    pub fn request_seat_control(
        &self,
        command_id: CommandId,
        input: RequestSeatControlInput,
    ) -> Result<super::CommitReceipt, StoreError> {
        // Runtime epoch is process-local invalidation context, not part of the caller's durable
        // command payload. Keeping it out of the hash preserves receipt replay after restart.
        let payload_hash = payload_hash(
            "request_seat_control",
            &(
                input.project,
                input.seat,
                input.expected_generation,
                input.expected_control_revision,
                input.actor,
                input.holder,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_seat(&transaction, input.project, input.seat)?;
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let revision = current_control_revision(&transaction, input.project, input.seat)?;
            if revision != input.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            let existing: Option<(String, String, Option<i64>)> = transaction
                .query_row(
                    "SELECT runtime_epoch,outcome,expected_generation FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2",
                    params![input.project.to_string(), input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let current_generation = current_occupant_generation(
                &transaction,
                input.seat,
                Timestamp::now(),
            )?;
            if let Some((epoch, outcome, stored_generation)) = existing {
                let stored_generation = stored_generation
                    .map(|value| {
                        Generation::new(u64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?)
                            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                    })
                    .transpose()?;
                if epoch == input.runtime_epoch.to_string()
                    && outcome == "acquired"
                    && stored_generation == current_generation
                {
                    return Err(StoreError::ControlBlocked);
                }
            }

            let next_revision = revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            transaction.execute(
                "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'paused',?3)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET desired_policy='paused',control_revision=excluded.control_revision",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            transaction.execute(
                "INSERT INTO seat_control_sessions(project_id,seat_id,request_id,expected_generation,control_revision,holder,runtime_epoch,actor_json,outcome,reason,lease_hash)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'pending',NULL,NULL)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET request_id=excluded.request_id,expected_generation=excluded.expected_generation,control_revision=excluded.control_revision,holder=excluded.holder,runtime_epoch=excluded.runtime_epoch,actor_json=excluded.actor_json,outcome='pending',reason=NULL,lease_hash=NULL",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    command_id.to_string(),
                    input.expected_generation.map(|generation| i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))).transpose()?,
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    input.holder.to_string(),
                    input.runtime_epoch.to_string(),
                    serde_json::to_string(&input.actor)?,
                ],
            )?;
            let receipt = append_control_event(
                &transaction,
                command_id,
                input.project,
                input.seat,
                command_id,
                input.expected_generation,
                next_revision,
                Some(input.holder),
                SeatControlOutcome::Pending,
                None,
                input.actor,
            )?;
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Acquires an opaque Runtime control lease only after the durable Store is quiescent.
    ///
    /// A blocked attempt is itself recorded and leaves the paused guard in place.
    ///
    /// # Errors
    /// Returns an error if the request, generation, control revision, or lease transition is
    /// stale, or if the database cannot persist the outcome and receipt atomically.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn acquire_seat_control(
        &self,
        command_id: CommandId,
        input: AcquireSeatControlInput,
    ) -> Result<AcquireSeatControlResult, StoreError> {
        let payload_hash = payload_hash(
            "acquire_seat_control",
            &(
                input.project,
                input.seat,
                input.request,
                input.expected_generation,
                input.expected_control_revision,
                input.actor,
                input.holder,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(status) = replay_receipt::<SeatControlStatus>(
                &transaction,
                command_id,
                &payload_hash,
            )? {
                let lease_valid = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM seat_control_sessions
                     WHERE project_id=?1 AND seat_id=?2 AND request_id=?3
                       AND control_revision=?4 AND outcome='acquired' AND lease_hash=?5)",
                    params![
                        input.project.to_string(),
                        input.seat.to_string(),
                        input.request.to_string(),
                        i64::try_from(status.control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        input.lease_hash.as_str(),
                    ],
                    |row| row.get::<_, bool>(0),
                )?;
                transaction.commit()?;
                return Ok(AcquireSeatControlResult { status, lease_valid });
            }
            validate_project_seat(&transaction, input.project, input.seat)?;
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let row: Option<(String, i64, String, String, String)> = transaction
                .query_row(
                    "SELECT request_id,control_revision,holder,runtime_epoch,outcome FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2",
                    params![input.project.to_string(), input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((request, revision, holder, epoch, outcome)) = row else {
                return Err(StoreError::InvalidTransition);
            };
            if parse_id::<CommandId>(&request)? != input.request
                || u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))? != input.expected_control_revision
                || holder != input.holder.to_string()
                || epoch != input.runtime_epoch.to_string()
                || outcome != "pending"
            {
                return Err(StoreError::RevisionConflict);
            }
            let current_revision = current_control_revision(&transaction, input.project, input.seat)?;
            if current_revision != input.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            ensure_delivery_paused(&transaction, input.project, input.seat)?;
            let reason = if input.runtime_quiescent {
                store_quiescence_blocker(&transaction, input.project, input.seat)?
            } else {
                Some(SeatControlReason::ExecutionInFlight)
            };
            let (outcome, lease_hash_text) = if reason.is_some() {
                (SeatControlOutcome::Blocked, None)
            } else {
                (SeatControlOutcome::Acquired, Some(input.lease_hash.as_str().to_owned()))
            };
            let next_revision = input.expected_control_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE seat_delivery_controls SET control_revision=?3 WHERE project_id=?1 AND seat_id=?2 AND control_revision=?4 AND desired_policy='paused'",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let changed = transaction.execute(
                "UPDATE seat_control_sessions SET outcome=?3,reason=?4,lease_hash=?5,control_revision=?8 WHERE project_id=?1 AND seat_id=?2 AND request_id=?6 AND control_revision=?7",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    control_outcome_text(outcome),
                    reason.map(control_reason_text),
                    lease_hash_text,
                    input.request.to_string(),
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let receipt = append_control_event(
                &transaction,
                command_id,
                input.project,
                input.seat,
                input.request,
                input.expected_generation,
                next_revision,
                Some(input.holder),
                outcome,
                reason,
                input.actor,
            )?;
            let status = SeatControlStatus {
                command_id,
                receipt: receipt.clone(),
                request: input.request,
                outcome,
                control_revision: next_revision,
                reason,
            };
            save_receipt(&transaction, &payload_hash, &status)?;
            transaction.commit()?;
            Ok(AcquireSeatControlResult {
                lease_valid: outcome == SeatControlOutcome::Acquired,
                status,
            })
        })
    }

    /// Commits explicit handback, revoking the lease and reopening automatic admission atomically.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, the seat/generation,
    /// request, lease, or control revision is stale, or the database cannot commit the handback.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn release_seat_control(
        &self,
        command_id: CommandId,
        input: ReleaseSeatControlInput,
    ) -> Result<SeatControlStatus, StoreError> {
        let payload_hash = payload_hash("release_seat_control", &input)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(status) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(status);
            }
            validate_project_seat(&transaction, input.project, input.seat)?;
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let row: Option<SeatControlSessionRow> = transaction
                .query_row(
                    "SELECT request_id,expected_generation,control_revision,holder,runtime_epoch,outcome,lease_hash FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2",
                    params![input.project.to_string(), input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
                )
                .optional()?;
            let Some((request, expected_generation, revision, holder, epoch, outcome, lease_hash)) = row else {
                return Err(StoreError::StaleFence);
            };
            let stored_generation = expected_generation
                .map(|generation| {
                    Generation::new(u64::try_from(generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                })
                .transpose()?;
            if parse_id::<CommandId>(&request)? != input.request
                || stored_generation != input.expected_generation
                || u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))? != input.expected_control_revision
                || holder != input.holder.to_string()
                || epoch != input.runtime_epoch.to_string()
                || outcome != "acquired"
                || lease_hash.as_deref() != Some(input.lease_hash.as_str())
            {
                return Err(StoreError::StaleFence);
            }
            let next_revision = input.expected_control_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE seat_delivery_controls SET desired_policy='automatic',control_revision=?3 WHERE project_id=?1 AND seat_id=?2 AND control_revision=?4",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let changed = transaction.execute(
                "UPDATE seat_control_sessions SET control_revision=?3,outcome='released',reason=NULL,lease_hash=NULL WHERE project_id=?1 AND seat_id=?2 AND request_id=?4 AND control_revision=?5",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    input.request.to_string(),
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            if let Some(generation) = input.expected_generation {
                let expired = transaction.execute(
                    "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2",
                    params![
                        input.seat.to_string(),
                        i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::StaleFence, source))?,
                        timestamp_text(Timestamp::now()),
                    ],
                )?;
                if expired != 1 {
                    return Err(StoreError::StaleFence);
                }
            }
            let receipt = append_control_event(
                &transaction,
                command_id,
                input.project,
                input.seat,
                input.request,
                input.expected_generation,
                next_revision,
                Some(input.holder),
                SeatControlOutcome::Released,
                None,
                input.actor,
            )?;
            let status = SeatControlStatus {
                command_id,
                receipt: receipt.clone(),
                request: input.request,
                outcome: SeatControlOutcome::Released,
                control_revision: next_revision,
                reason: None,
            };
            save_receipt(&transaction, &payload_hash, &status)?;
            transaction.commit()?;
            Ok(status)
        })
    }

    /// Returns the complete durable seat projection and event cursor from one `SQLite` snapshot.
    ///
    /// The snapshot is whole-or-error. Runtime-only control axes remain `Unknown` in this Store
    /// projection and must be filled from Runtime observations by the facade.
    ///
    /// # Errors
    /// Returns an error if the project is missing, the requested limit is invalid, or a persisted
    /// row cannot be decoded.
    pub fn seat_view_snapshot(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<SeatViewSnapshot, StoreError> {
        if limit == 0 || limit > MAX_SEAT_VIEW_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let snapshot = seat_view_snapshot_in_transaction(&transaction, project, limit)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Reuses an eligible project seat or creates a native assistant when the complete roster is
    /// empty or every seat is known to be running. The request command ID is the idempotency key.
    /// The selected seat is stored in the existing receipt JSON payload and returned on replay.
    ///
    /// # Errors
    /// Returns an error for an unavailable or changed roster, an ineligible explicit seat, a
    /// blocked project policy, a conflicting command receipt, or persistence failure.
    pub fn ensure_native_seat_for_start(
        &self,
        input: EnsureNativeSeatInput,
    ) -> Result<EnsureNativeSeatReceipt, StoreError> {
        let hash = payload_hash(
            "ensure_native_seat_for_start",
            &(input.project, input.candidate, input.explicitly_selected),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<StoredNativeSeatReceipt>(&transaction, input.command_id, &hash)?
            {
                return Ok(EnsureNativeSeatReceipt {
                    command_id: receipt.command_id,
                    seat: receipt.seat,
                    created: receipt.created,
                });
            }
            ensure_project_active(&transaction, input.project)?;

            let snapshot = seat_view_snapshot_in_transaction(
                &transaction,
                input.project,
                MAX_SEAT_VIEW_LIMIT,
            )?;
            if snapshot.cursor != input.expected_cursor {
                return Err(StoreError::RevisionConflict);
            }
            let selected = select_seat_for_start(&snapshot, input.explicitly_selected)?;
            let (seat, created, cursor) = if let Some(seat) = selected {
                (seat, false, None)
            } else {
                if !can_provision_native_seat(&transaction, &snapshot)? {
                    return Err(StoreError::LifecycleBlocked);
                }
                create_native_assistant(
                    &transaction,
                    input.project,
                    input.candidate,
                    input.command_id,
                )?
            };
            let stored = StoredNativeSeatReceipt {
                command_id: input.command_id,
                first_cursor: cursor,
                last_cursor: cursor,
                task: None,
                queue_item: None,
                seat,
                created,
            };
            save_receipt(&transaction, &hash, &stored)?;
            transaction.commit()?;
            Ok(EnsureNativeSeatReceipt {
                command_id: input.command_id,
                seat,
                created,
            })
        })
    }

    /// Changes the persisted desired policy with occupant-generation and control-revision CAS.
    ///
    /// Receipt lookup is performed before precondition checks so exact retries remain idempotent.
    ///
    /// # Errors
    /// Returns an error if the project/seat is missing, a precondition conflicts, or persistence
    /// fails.
    pub fn set_seat_delivery_policy(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_generation: Option<Generation>,
        expected_control_revision: u64,
        policy: DeliveryPolicy,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "set_seat_delivery_policy",
            &(
                project,
                seat,
                expected_generation,
                expected_control_revision,
                policy,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_seat(&transaction, project, seat)?;
            validate_expected_generation(
                &transaction,
                seat,
                expected_generation,
                Timestamp::now(),
            )?;
            let revision = current_control_revision(&transaction, project, seat)?;
            if revision != expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            let unresolved_control: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2 AND outcome IN ('pending','blocked','acquired'))",
                params![project.to_string(), seat.to_string()],
                |row| row.get(0),
            )?;
            if unresolved_control {
                return Err(StoreError::ControlBlocked);
            }
            let next_revision = revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let revision_sql = i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            transaction.execute(
                "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,?3,?4) ON CONFLICT(project_id,seat_id) DO UPDATE SET desired_policy=excluded.desired_policy,control_revision=excluded.control_revision",
                params![project.to_string(), seat.to_string(), policy_text(policy), revision_sql],
            )?;
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::SeatDeliveryControl(seat),
                next_revision,
                command_id,
                Actor::User,
                DomainEvent::SeatDeliveryPolicyChanged {
                    seat,
                    policy,
                    control_revision: next_revision,
                },
            )?;
            let receipt = empty_receipt(command_id, cursor);
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists a held delivery without retaining payload bytes in `SQLite`.
    ///
    /// # Errors
    /// Returns an error if the project/seat is missing, a precondition conflicts, the delivery ID
    /// is already in use, or persistence fails.
    pub fn record_held_delivery(
        &self,
        command_id: CommandId,
        input: HeldDeliveryInput,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("record_held_delivery", &input)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_seat(&transaction, input.project, input.seat)?;
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let control_revision =
                current_control_revision(&transaction, input.project, input.seat)?;
            if control_revision != input.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            let duplicate: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1)",
                [input.id.to_string()],
                |row| row.get(0),
            )?;
            if duplicate {
                return Err(StoreError::HeldDeliveryConflict);
            }
            let created_at = Timestamp::now();
            let record = HeldDeliveryRecord {
                id: input.id,
                project: input.project,
                seat: input.seat,
                original_generation: input.expected_generation,
                source: input.source,
                payload: input.payload,
                reason: input.reason,
                created_at,
                control_revision,
                revision: 1,
                disposition: HeldDeliveryDisposition::Held,
            };
            let record_json = serde_json::to_string(&record)?;
            let created_at_text = timestamp_text(created_at);
            transaction.execute(
                "INSERT INTO held_deliveries(id,project_id,seat_id,original_generation,source_command_id,created_at,control_revision,revision,disposition,record_json) VALUES(?1,?2,?3,?4,?5,?6,?7,1,'held',?8)",
                params![
                    record.id.to_string(),
                    record.project.to_string(),
                    record.seat.to_string(),
                    record
                        .original_generation
                        .map(|generation| {
                            i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                        })
                        .transpose()?,
                    record.source.command.to_string(),
                    created_at_text,
                    i64::try_from(control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    record_json,
                ],
            )?;
            let scope = Scope::new(record.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::HeldDelivery(record.id),
                1,
                command_id,
                record.source.actor,
                DomainEvent::HeldDeliveryRecorded { record },
            )?;
            let receipt = empty_receipt(command_id, cursor);
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Retires a still-held item with an auditable revision-checked command.
    ///
    /// # Errors
    /// Returns an error if the project/seat/delivery is missing, the item is not held, its revision
    /// conflicts, or persistence fails.
    pub fn retire_held_delivery(
        &self,
        input: RetireHeldDeliveryInput,
    ) -> Result<CommitReceipt, StoreError> {
        let RetireHeldDeliveryInput {
            command_id,
            project,
            seat,
            delivery,
            expected_revision,
            actor,
            reason,
        } = input;
        let payload_hash = payload_hash(
            "retire_held_delivery",
            &(project, seat, delivery, expected_revision, actor, reason),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_seat(&transaction, project, seat)?;
            let row: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT revision,record_json FROM held_deliveries WHERE id=?1 AND project_id=?2 AND seat_id=?3 AND disposition='held'",
                    params![delivery.to_string(), project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((revision, record_json)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1 AND project_id=?2 AND seat_id=?3)",
                    params![delivery.to_string(), project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists { StoreError::InvalidTransition } else { StoreError::HeldDeliveryNotFound });
            };
            if u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))? != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let mut record: HeldDeliveryRecord = serde_json::from_str(&record_json)?;
            let next_revision = expected_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let at = Timestamp::now();
            record.revision = next_revision;
            record.disposition = HeldDeliveryDisposition::Retired {
                reason,
                actor,
                command: command_id,
                at,
            };
            let updated = transaction.execute(
                "UPDATE held_deliveries SET revision=?2,disposition='retired',retired_reason=?3,retired_actor=?4,disposition_command_id=?5,disposition_at=?6,record_json=?7 WHERE id=?1 AND revision=?8 AND disposition='held'",
                params![
                    delivery.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    retirement_reason_text(reason),
                    serde_json::to_string(&actor)?,
                    command_id.to_string(),
                    timestamp_text(at),
                    serde_json::to_string(&record)?,
                    revision,
                ],
            )?;
            if updated != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::HeldDelivery(delivery),
                next_revision,
                command_id,
                actor,
                DomainEvent::HeldDeliveryRetired {
                    delivery,
                    record_revision: next_revision,
                    reason,
                },
            )?;
            let receipt = empty_receipt(command_id, cursor);
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns a stable keyset page of currently held details; retired items remain in events.
    ///
    /// # Errors
    /// Returns an error if the project/seat is missing, the limit or cursor is invalid, or a
    /// persisted record cannot be decoded.
    pub fn held_delivery_page(
        &self,
        project: ProjectId,
        seat: SeatId,
        after: Option<HeldDeliveryCursor>,
        limit: usize,
    ) -> Result<HeldDeliveryPage, StoreError> {
        if limit == 0 || limit > MAX_HELD_DELIVERY_PAGE_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        if after.is_some_and(|cursor| {
            cursor.project != project
                || cursor.seat != seat
                || cursor.after_sequence < 0
                || cursor.snapshot_sequence < cursor.after_sequence
        }) {
            return Err(StoreError::InvalidHeldDeliveryCursor);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let current_cursor = current_event_cursor(&transaction, project)?;
            if after.is_some_and(|cursor| cursor.snapshot_event_cursor > current_cursor) {
                return Err(StoreError::InvalidHeldDeliveryCursor);
            }
            let snapshot_event_cursor =
                after.map_or(current_cursor, |cursor| cursor.snapshot_event_cursor);
            let max_sequence: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(sequence),0) FROM held_deliveries WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
                |row| row.get(0),
            )?;
            let snapshot_sequence = after.map_or(max_sequence, |cursor| cursor.snapshot_sequence);
            let after_sequence = after.map_or(0, |cursor| cursor.after_sequence);
            let mut statement = transaction.prepare(
                "SELECT sequence,record_json FROM held_deliveries WHERE project_id=?1 AND seat_id=?2 AND disposition='held' AND sequence>?3 AND sequence<=?4 ORDER BY sequence LIMIT ?5",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    seat.to_string(),
                    after_sequence,
                    snapshot_sequence,
                    i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )?;
            let mut result = Vec::new();
            for row in rows {
                let (sequence, json) = row?;
                result.push((sequence, serde_json::from_str::<HeldDeliveryRecord>(&json)?));
            }
            let has_more = result.len() > limit;
            result.truncate(limit);
            let next_cursor = if has_more {
                result.last().map(|(sequence, _)| HeldDeliveryCursor {
                    project,
                    seat,
                    after_sequence: *sequence,
                    snapshot_sequence,
                    snapshot_event_cursor,
                })
            } else {
                None
            };
            let records = result.into_iter().map(|(_, record)| record).collect();
            drop(statement);
            transaction.commit()?;
            Ok(HeldDeliveryPage {
                project,
                seat,
                cursor: snapshot_event_cursor,
                records,
                next_cursor,
            })
        })
    }

    /// Reads one durable held-delivery record, including retired/submitted dispositions, for
    /// Runtime replay validation. The lookup is bounded to a single project/seat/item tuple.
    ///
    /// # Errors
    /// Returns an error if the project/seat is invalid, the record is missing or malformed, or
    /// `SQLite` cannot complete the read.
    pub fn held_delivery(
        &self,
        project: ProjectId,
        seat: SeatId,
        delivery: HeldDeliveryId,
    ) -> Result<HeldDeliveryRecord, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let record_json: Option<String> = transaction
                .query_row(
                    "SELECT record_json FROM held_deliveries
                     WHERE id=?1 AND project_id=?2 AND seat_id=?3",
                    params![delivery.to_string(), project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let record_json = record_json.ok_or(StoreError::HeldDeliveryNotFound)?;
            let record: HeldDeliveryRecord = serde_json::from_str(&record_json)?;
            if record.id != delivery || record.project != project || record.seat != seat {
                return Err(StoreError::MalformedRecord);
            }
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Returns one bounded transcript page from a coherent `SQLite` snapshot.
    ///
    /// The first page freezes the run's current high-water sequence and project event cursor.
    /// Continuations preserve those values, so later commits do not shift the page boundary.
    /// `max_bytes` bounds serialized artifact-reference metadata; artifact bytes are loaded and
    /// verified separately by Runtime when rendering transcript content.
    ///
    /// # Errors
    /// Returns an error for invalid membership/cursor, a sequence gap, an over-limit page, or
    /// malformed persisted data.
    #[allow(clippy::too_many_lines)]
    pub fn transcript_page(
        &self,
        project: ProjectId,
        run: hull_core::RunId,
        after: Option<TranscriptCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<TranscriptPage, StoreError> {
        if limit == 0
            || limit > MAX_TRANSCRIPT_PAGE_LIMIT
            || max_bytes == 0
            || max_bytes > MAX_TRANSCRIPT_PAGE_BYTES
        {
            return Err(StoreError::LimitExceeded);
        }
        if after.is_some_and(|cursor| {
            cursor.project() != project
                || cursor.run() != run
                || cursor
                    .after_sequence()
                    .is_some_and(|sequence| sequence > cursor.high_water_sequence())
        }) {
            return Err(StoreError::InvalidTranscriptCursor);
        }

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let run_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM runs WHERE id=?1",
                    [run.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(run_project) = run_project else {
                return Err(StoreError::RunNotFound);
            };
            if parse_id::<ProjectId>(&run_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }

            let current_cursor = current_event_cursor(&transaction, project)?;
            let latest_sequence: Option<i64> = transaction.query_row(
                "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let (snapshot_cursor, high_water_sequence, after_sequence) = match after {
                Some(cursor) => {
                    let high_water =
                        i64::try_from(cursor.high_water_sequence()).map_err(|source| {
                            StoreError::caused(StoreError::InvalidTranscriptCursor, source)
                        })?;
                    if cursor.snapshot_cursor() > current_cursor
                        || latest_sequence.is_none_or(|latest| latest < high_water)
                    {
                        return Err(StoreError::InvalidTranscriptCursor);
                    }
                    (
                        cursor.snapshot_cursor(),
                        Some(high_water),
                        cursor
                            .after_sequence()
                            .map(|sequence| {
                                i64::try_from(sequence).map_err(|source| {
                                    StoreError::caused(StoreError::InvalidTranscriptCursor, source)
                                })
                            })
                            .transpose()?,
                    )
                }
                None => (current_cursor, latest_sequence, None),
            };
            let Some(high_water) = high_water_sequence else {
                transaction.commit()?;
                return Ok(TranscriptPage {
                    project,
                    run,
                    snapshot_cursor,
                    high_water_sequence: None,
                    records: Vec::new(),
                    next_cursor: None,
                });
            };

            let mut statement = transaction.prepare(
                "SELECT sequence,artifact_json FROM transcripts
                 WHERE run_id=?1 AND (?2 IS NULL OR sequence>?2) AND sequence<=?3
                 ORDER BY sequence LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    run.to_string(),
                    after_sequence,
                    high_water,
                    i64::try_from(limit + 1)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )?;
            let mut records = Vec::with_capacity(limit.min(16));
            let mut serialized_bytes = 0usize;
            let mut has_more = false;
            let mut expected_sequence = after_sequence
                .map(|sequence| sequence.checked_add(1).ok_or(StoreError::TranscriptGap))
                .transpose()?;
            for row in rows {
                let (sequence, artifact_json) = row?;
                if records.len() == limit {
                    has_more = true;
                    break;
                }
                match expected_sequence {
                    Some(expected) if sequence != expected => {
                        return Err(StoreError::TranscriptGap);
                    }
                    None if !(0..=1).contains(&sequence) => {
                        return Err(StoreError::TranscriptGap);
                    }
                    None | Some(_) => {}
                }
                let next_size = serialized_bytes
                    .checked_add(artifact_json.len())
                    .ok_or(StoreError::LimitExceeded)?;
                if next_size > max_bytes {
                    if records.is_empty() {
                        return Err(StoreError::LimitExceeded);
                    }
                    has_more = true;
                    break;
                }
                serialized_bytes = next_size;
                expected_sequence = Some(sequence.checked_add(1).ok_or(StoreError::TranscriptGap)?);
                records.push(TranscriptRecord {
                    run,
                    sequence: u64::try_from(sequence).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    artifact: serde_json::from_str(&artifact_json)?,
                });
            }
            let last_sequence = records
                .last()
                .map(|record| {
                    i64::try_from(record.sequence)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                })
                .transpose()?;
            let already_at_high_water = after_sequence == Some(high_water);
            if !has_more && last_sequence != Some(high_water) && !already_at_high_water {
                return Err(StoreError::TranscriptGap);
            }
            let next_cursor = if has_more {
                Some(TranscriptCursor::new(
                    project,
                    run,
                    last_sequence
                        .map(|sequence| {
                            u64::try_from(sequence).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })
                        })
                        .transpose()?,
                    u64::try_from(high_water).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    snapshot_cursor,
                ))
            } else {
                None
            };
            drop(statement);
            transaction.commit()?;
            Ok(TranscriptPage {
                project,
                run,
                snapshot_cursor,
                high_water_sequence: Some(
                    u64::try_from(high_water).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                ),
                records,
                next_cursor,
            })
        })
    }
}

pub(super) fn validate_project_seat(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let project_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !project_exists {
        return Err(StoreError::ProjectNotFound);
    }
    let seat_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
        params![seat.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if !seat_exists {
        return Err(StoreError::SeatNotFound);
    }
    Ok(())
}

pub(super) fn validate_expected_generation(
    transaction: &Transaction<'_>,
    seat: SeatId,
    expected: Option<Generation>,
    now: Timestamp,
) -> Result<(), StoreError> {
    if current_occupant_generation(transaction, seat, now)? == expected {
        Ok(())
    } else {
        Err(StoreError::StaleFence)
    }
}

fn current_occupant_generation(
    transaction: &Transaction<'_>,
    seat: SeatId,
    now: Timestamp,
) -> Result<Option<Generation>, StoreError> {
    let lease: Option<(i64, String)> = transaction
        .query_row(
            "SELECT generation,expires_at FROM owner_leases WHERE seat_id=?1",
            [seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((generation, expires_at)) = lease else {
        return Ok(None);
    };
    if !is_unexpired(&expires_at, now.as_utc()) {
        return Ok(None);
    }
    Ok(Some(
        Generation::new(
            u64::try_from(generation)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        )
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    ))
}

pub(super) fn current_control_revision(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<u64, StoreError> {
    let revision: Option<i64> = transaction
        .query_row(
            "SELECT control_revision FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    u64::try_from(revision.unwrap_or(0))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn current_event_cursor(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<EventCursor, StoreError> {
    let cursor: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
        [project.to_string()],
        |row| row.get(0),
    )?;
    Ok(EventCursor::new(u64::try_from(cursor).map_err(
        |source| StoreError::caused(StoreError::MalformedRecord, source),
    )?))
}

fn empty_receipt(command_id: CommandId, cursor: EventCursor) -> CommitReceipt {
    CommitReceipt {
        command_id,
        first_cursor: Some(cursor),
        last_cursor: Some(cursor),
        task: None,
        queue_item: None,
    }
}

fn ensure_delivery_paused(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let policy: Option<String> = transaction
        .query_row(
            "SELECT desired_policy FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if policy.as_deref() == Some("paused") {
        Ok(())
    } else {
        Err(StoreError::InvalidTransition)
    }
}

pub(super) fn ensure_automatic_admission(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let paused: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2 AND desired_policy='paused')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    let acquired: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2 AND outcome='acquired')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if paused || acquired {
        return Err(StoreError::ControlBlocked);
    }
    let human_controlled: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM human_control_state WHERE project_id=?1 AND seat_id=?2 AND expires_at>?3)",
        params![project.to_string(), seat.to_string(), now.as_utc().to_rfc3339()],
        |row| row.get(0),
    )?;
    if human_controlled {
        return Err(StoreError::HumanControlActive);
    }
    Ok(())
}

pub(super) fn seat_message_hold_reason(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    expected_generation: Option<Generation>,
    now: Timestamp,
) -> Result<Option<HeldDeliveryReason>, StoreError> {
    if current_occupant_generation(transaction, seat, now)? != expected_generation {
        return Ok(Some(HeldDeliveryReason::GenerationChanged));
    }

    let policy: Option<String> = transaction
        .query_row(
            "SELECT desired_policy FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(policy) = policy else {
        return Ok(Some(HeldDeliveryReason::ControlStateUnknown));
    };
    match parse_policy(&policy)? {
        DeliveryPolicy::Paused => return Ok(Some(HeldDeliveryReason::DeliveryPaused)),
        DeliveryPolicy::Automatic => {}
    }

    let human_controlled: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2 AND outcome='acquired')
         OR EXISTS(SELECT 1 FROM human_control_state WHERE project_id=?1 AND seat_id=?2 AND expires_at>?3)",
        params![project.to_string(), seat.to_string(), now.as_utc().to_rfc3339()],
        |row| row.get(0),
    )?;
    if human_controlled {
        return Ok(Some(HeldDeliveryReason::HumanControlActive));
    }

    let run_active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running')
         OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id
                   WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.state='running')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if run_active {
        return Ok(Some(HeldDeliveryReason::SeatBusy));
    }

    Ok(None)
}

fn store_quiescence_blocker(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Option<SeatControlReason>, StoreError> {
    let active_run: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if active_run {
        return Ok(Some(SeatControlReason::ExecutionInFlight));
    }
    let active_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.state='running')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if active_attempt {
        return Ok(Some(SeatControlReason::ExecutionInFlight));
    }
    let unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND e.state IN ('intent','dispatched','unknown'))",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if unsettled_effect {
        return Ok(Some(SeatControlReason::UncancellableOperation));
    }
    let staged_write: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM staged_writes w JOIN runs r ON r.id=w.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND w.state='pending')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    Ok(staged_write.then_some(SeatControlReason::UncancellableOperation))
}

#[allow(clippy::too_many_arguments)]
fn append_control_event(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    request: CommandId,
    expected_generation: Option<Generation>,
    control_revision: u64,
    holder: Option<ControlHolderId>,
    outcome: SeatControlOutcome,
    reason: Option<SeatControlReason>,
    actor: Actor,
) -> Result<CommitReceipt, StoreError> {
    let scope = Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let cursor = append_event(
        transaction,
        &scope,
        AggregateId::SeatDeliveryControl(seat),
        control_revision,
        command_id,
        actor,
        DomainEvent::SeatControlChanged {
            seat,
            request,
            expected_generation,
            control_revision,
            holder,
            outcome,
            reason,
        },
    )?;
    Ok(empty_receipt(command_id, cursor))
}

fn control_outcome_text(outcome: SeatControlOutcome) -> &'static str {
    match outcome {
        SeatControlOutcome::Pending => "pending",
        SeatControlOutcome::Blocked => "blocked",
        SeatControlOutcome::Acquired => "acquired",
        SeatControlOutcome::Released => "released",
    }
}

fn control_reason_text(reason: SeatControlReason) -> &'static str {
    match reason {
        SeatControlReason::DeliveryInFlight => "delivery_in_flight",
        SeatControlReason::ExecutionInFlight => "execution_in_flight",
        SeatControlReason::UncancellableOperation => "uncancellable_operation",
        SeatControlReason::StaleGeneration => "stale_generation",
        SeatControlReason::StoreUnavailable => "store_unavailable",
        SeatControlReason::UnsupportedOperation => "unsupported_operation",
    }
}

fn policy_text(policy: DeliveryPolicy) -> &'static str {
    match policy {
        DeliveryPolicy::Automatic => "automatic",
        DeliveryPolicy::Paused => "paused",
    }
}

fn parse_policy(value: &str) -> Result<DeliveryPolicy, StoreError> {
    match value {
        "automatic" => Ok(DeliveryPolicy::Automatic),
        "paused" => Ok(DeliveryPolicy::Paused),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn retirement_reason_text(reason: HeldDeliveryRetirementReason) -> &'static str {
    match reason {
        HeldDeliveryRetirementReason::UserDiscarded => "user_discarded",
        HeldDeliveryRetirementReason::Superseded => "superseded",
    }
}

pub(super) fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp
        .as_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

fn project_seat_view(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    display_name: String,
    observed_at: Timestamp,
) -> Result<SeatView, StoreError> {
    let lifecycle: Option<(String, String)> = transaction
        .query_row(
            "SELECT state,last_activity_utc FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (lifecycle, last_activity) = if let Some((state, last_activity)) = lifecycle {
        (
            ViewAvailability::Available(parse_seat_lifecycle_state(&state)?),
            LastActivity::At(parse_timestamp(&last_activity)?),
        )
    } else {
        let has_runs: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2)",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )?;
        (
            ViewAvailability::Unknown,
            if has_runs {
                LastActivity::Unknown
            } else {
                LastActivity::NeverActive
            },
        )
    };
    let generation = current_occupant_generation(transaction, seat, observed_at)?;
    let (attention, current_run, current_task, route_label) =
        run_projection(transaction, project, seat)?;
    let usage = aggregate_usage(transaction, project, seat)?;
    let policy: Option<String> = transaction
        .query_row(
            "SELECT desired_policy FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let control_revision = current_control_revision(transaction, project, seat)?;
    let held_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM held_deliveries WHERE project_id=?1 AND seat_id=?2 AND disposition='held'",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    Ok(SeatView {
        project,
        seat,
        pod: ViewAvailability::Unsupported,
        generation: ViewAvailability::Available(generation),
        display_name,
        lifecycle,
        attention,
        current_task,
        current_run,
        route_label,
        last_activity,
        usage: ViewAvailability::Available(usage),
        delivery: SeatDeliveryControl {
            desired_policy: policy
                .map(|value| parse_policy(&value).map(ViewAvailability::Available))
                .transpose()?
                .unwrap_or(ViewAvailability::Unknown),
            effective_guard: DeliveryGuardState::Unknown,
            execution: ExecutionState::Unknown,
            quiescence: QuiescenceState::Unknown,
            control_revision: ViewAvailability::Available(control_revision),
            held_delivery_count: ViewAvailability::Available(
                u64::try_from(held_count)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            ),
            reason: None,
        },
    })
}

fn seat_view_snapshot_in_transaction(
    transaction: &Transaction<'_>,
    project: ProjectId,
    limit: usize,
) -> Result<SeatViewSnapshot, StoreError> {
    if limit == 0 || limit > MAX_SEAT_VIEW_LIMIT {
        return Err(StoreError::LimitExceeded);
    }
    let project_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !project_exists {
        return Err(StoreError::ProjectNotFound);
    }
    let cursor = current_event_cursor(transaction, project)?;
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM seats WHERE project_id=?1",
        [project.to_string()],
        |row| row.get(0),
    )?;
    let seat_count = usize::try_from(count)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if seat_count > limit {
        return Err(StoreError::LimitExceeded);
    }
    let observed_at = Timestamp::now();
    let mut statement = transaction
        .prepare("SELECT id,name FROM seats WHERE project_id=?1 ORDER BY created_at,id")?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut seats = Vec::with_capacity(seat_count);
    for row in rows {
        let (seat_text, name) = row?;
        let seat = parse_id::<SeatId>(&seat_text)?;
        seats.push(project_seat_view(
            transaction,
            project,
            seat,
            name,
            observed_at,
        )?);
    }
    Ok(SeatViewSnapshot {
        project,
        cursor,
        observed_at,
        availability: ViewAvailability::Available(()),
        seats,
    })
}

fn select_seat_for_start(
    snapshot: &SeatViewSnapshot,
    explicitly_selected: Option<SeatId>,
) -> Result<Option<SeatId>, StoreError> {
    if let Some(seat_id) = explicitly_selected {
        return snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == seat_id && seat_is_start_eligible(seat))
            .map(|seat| Some(seat.seat))
            .ok_or(StoreError::LifecycleBlocked);
    }
    if let Some(seat) = snapshot
        .seats
        .iter()
        .filter(|seat| seat_is_start_eligible(seat))
        .min_by_key(|seat| {
            let lifecycle_rank = match seat.lifecycle {
                ViewAvailability::Available(
                    hull_core::SeatLifecycleState::Awake
                    | hull_core::SeatLifecycleState::IdlePending,
                ) => 0,
                ViewAvailability::Available(hull_core::SeatLifecycleState::Dormant) => 1,
                ViewAvailability::Unknown => 2,
                ViewAvailability::Unavailable | ViewAvailability::Unsupported => 3,
            };
            (lifecycle_rank, seat.seat)
        })
    {
        return Ok(Some(seat.seat));
    }
    Ok(None)
}

fn seat_is_start_eligible(seat: &SeatView) -> bool {
    seat.attention == SeatAttention::None
        && matches!(seat.current_run, ViewAvailability::Available(None))
        && matches!(
            seat.delivery.desired_policy,
            ViewAvailability::Available(DeliveryPolicy::Automatic)
        )
        && matches!(
            seat.lifecycle,
            ViewAvailability::Available(
                hull_core::SeatLifecycleState::Awake
                    | hull_core::SeatLifecycleState::IdlePending
                    | hull_core::SeatLifecycleState::Dormant
            ) | ViewAvailability::Unknown
        )
}

fn can_provision_native_seat(
    transaction: &Transaction<'_>,
    snapshot: &SeatViewSnapshot,
) -> Result<bool, StoreError> {
    if snapshot.seats.is_empty() {
        return Ok(!project_has_active_human_control(
            transaction,
            snapshot.project,
        )?);
    }
    let all_known_busy = snapshot.seats.iter().all(|seat| {
        seat.attention == SeatAttention::None
            && matches!(seat.current_run, ViewAvailability::Available(Some(_)))
            && matches!(
                seat.delivery.desired_policy,
                ViewAvailability::Available(DeliveryPolicy::Automatic)
            )
            && matches!(
                seat.lifecycle,
                ViewAvailability::Available(_) | ViewAvailability::Unknown
            )
    });
    Ok(all_known_busy && !project_has_active_human_control(transaction, snapshot.project)?)
}

fn project_has_active_human_control(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<bool, StoreError> {
    let now = timestamp_text(Timestamp::now());
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM human_control_leases WHERE project_id=?1 AND expires_at>?2)",
            params![project.to_string(), now],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn ensure_project_active(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<(), StoreError> {
    let archived_at: Option<Option<String>> = transaction
        .query_row(
            "SELECT archived_at FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    match archived_at {
        None => Err(StoreError::ProjectNotFound),
        Some(Some(_)) => Err(StoreError::ProjectArchived),
        Some(None) => Ok(()),
    }
}

fn create_native_assistant(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    command_id: CommandId,
) -> Result<(SeatId, bool, Option<EventCursor>), StoreError> {
    let mut statement = transaction.prepare("SELECT name FROM seats WHERE project_id=?1")?;
    let existing_names = statement
        .query_map([project.to_string()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    let name = next_native_assistant_name(&existing_names);
    let role = "assistant";
    let created_at = timestamp_text(Timestamp::now());
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![
            seat.to_string(),
            project.to_string(),
            name,
            role,
            created_at
        ],
    )?;
    transaction.execute(
        "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'automatic',0)",
        params![project.to_string(), seat.to_string()],
    )?;
    let scope = Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let cursor = append_event(
        transaction,
        &scope,
        AggregateId::Seat(seat),
        1,
        command_id,
        Actor::User,
        DomainEvent::SeatCreated {
            seat,
            name: name.clone(),
            role: role.to_owned(),
        },
    )?;
    Ok((seat, true, Some(cursor)))
}

fn next_native_assistant_name(existing_names: &[String]) -> String {
    let candidate = |index: usize| {
        if index == 0 {
            "Builder".to_owned()
        } else {
            format!("Builder {}", index.saturating_add(1))
        }
    };
    (0..=existing_names.len())
        .map(candidate)
        .find(|candidate| {
            !existing_names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate))
        })
        .unwrap_or_else(|| format!("Builder {}", existing_names.len().saturating_add(2)))
}

type RunProjection = (
    SeatAttention,
    ViewAvailability<Option<RunId>>,
    ViewAvailability<Option<SeatTaskSummary>>,
    ViewAvailability<Option<String>>,
);

fn run_projection(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<RunProjection, StoreError> {
    let mut statement = transaction.prepare(
        // RunId and AttemptId are UUIDv7 (`Uuid::now_v7`), so their timestamp prefix provides
        // best-effort recency ordering for this display projection. Equal-timestamp ties are
        // arbitrary; this ordering is not used for authority or lifecycle decisions.
        "SELECT id,task_id,state FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running' ORDER BY id DESC LIMIT 2",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut runs = Vec::new();
    for row in rows {
        runs.push(row?);
    }
    if runs.len() > 1 {
        return Ok((
            SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Blocked,
            },
            ViewAvailability::Unknown,
            ViewAvailability::Unknown,
            ViewAvailability::Unknown,
        ));
    }
    if let Some((run_text, task_text, _)) = runs.first() {
        let run = parse_id::<RunId>(run_text)?;
        let task = parse_id::<TaskId>(task_text)?;
        let title: String = transaction.query_row(
            "SELECT title FROM tasks WHERE id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| row.get(0),
        )?;
        let route_json: Option<String> = transaction
            .query_row(
                "SELECT route_json FROM attempts WHERE run_id=?1 AND state='running' ORDER BY attempt_id DESC LIMIT 1",
                [run.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let route_label = route_json
            .map(|json| -> Result<String, StoreError> {
                let route: AttemptRouteSnapshot = serde_json::from_str(&json)?;
                Ok(format!("{} / {}", route.provider, route.model))
            })
            .transpose()?;
        return Ok((
            SeatAttention::None,
            ViewAvailability::Available(Some(run)),
            ViewAvailability::Available(Some(SeatTaskSummary { id: task, title })),
            route_label.map_or(ViewAvailability::Unknown, |label| {
                ViewAvailability::Available(Some(label))
            }),
        ));
    }
    let mut statement = transaction.prepare(
        "SELECT id,task_id,state FROM runs WHERE project_id=?1 AND owner_seat=?2 ORDER BY id DESC LIMIT 1",
    )?;
    let latest = statement
        .query_row(params![project.to_string(), seat.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    let attention = latest
        .as_ref()
        .map_or(SeatAttention::None, |(_, _, state)| match state.as_str() {
            "failed" => SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Failed,
            },
            "uncertain" => SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Blocked,
            },
            "interrupted" => SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Stale,
            },
            _ => SeatAttention::None,
        });
    Ok((
        attention,
        ViewAvailability::Available(None),
        ViewAvailability::Available(None),
        ViewAvailability::Available(None),
    ))
}

struct UsageAccumulator {
    attempts_with_usage: BTreeSet<(RunId, AttemptId)>,
    token_total: TokenUsage,
    costs_by_currency: BTreeMap<String, u64>,
    catalog_revisions: BTreeSet<String>,
    token_complete: bool,
    cost_complete: bool,
    status: UsageStatus,
    token_record_count: usize,
    cache_write_details: Option<CacheWriteDetails>,
    cache_write_details_complete: bool,
}

impl UsageAccumulator {
    fn new() -> Self {
        Self {
            attempts_with_usage: BTreeSet::new(),
            token_total: TokenUsage::default(),
            costs_by_currency: BTreeMap::new(),
            catalog_revisions: BTreeSet::new(),
            token_complete: true,
            cost_complete: true,
            status: UsageStatus::ProviderReported,
            token_record_count: 0,
            cache_write_details: None,
            cache_write_details_complete: true,
        }
    }

    fn add_record(&mut self, record: &UsageRecord) -> Result<(), StoreError> {
        self.attempts_with_usage
            .insert((record.run, record.attempt));
        self.status = less_certain_usage_status(self.status, record.status);
        if let Some(tokens) = record.tokens {
            self.token_total.input = self
                .token_total
                .input
                .checked_add(tokens.input)
                .ok_or(StoreError::MalformedRecord)?;
            self.token_total.output = self
                .token_total
                .output
                .checked_add(tokens.output)
                .ok_or(StoreError::MalformedRecord)?;
            self.token_total.cache_read = self
                .token_total
                .cache_read
                .checked_add(tokens.cache_read)
                .ok_or(StoreError::MalformedRecord)?;
            self.token_total.cache_write = self
                .token_total
                .cache_write
                .checked_add(tokens.cache_write)
                .ok_or(StoreError::MalformedRecord)?;
            self.token_record_count += 1;
            self.cache_write_details = match (self.cache_write_details, tokens.cache_write_details)
            {
                (None, Some(details)) if self.cache_write_details_complete => Some(details),
                (Some(current), Some(details)) if self.cache_write_details_complete => {
                    if let Some(total) = add_cache_write_details(current, details)? {
                        Some(total)
                    } else {
                        self.cache_write_details_complete = false;
                        None
                    }
                }
                _ => {
                    self.cache_write_details_complete = false;
                    None
                }
            };
        } else {
            self.token_complete = false;
            self.cache_write_details_complete = false;
        }
        if let Some(cost) = &record.cost {
            let amount = self
                .costs_by_currency
                .entry(cost.currency.as_str().to_owned())
                .or_default();
            *amount = amount
                .checked_add(cost.micros)
                .ok_or(StoreError::MalformedRecord)?;
        } else {
            self.cost_complete = false;
        }
        if let Some(revision) = &record.route.price_catalog_revision {
            self.catalog_revisions.insert(revision.clone());
        }
        Ok(())
    }

    fn finish(mut self, attempt_count: usize, has_records: bool) -> Result<SeatUsage, StoreError> {
        if self.attempts_with_usage.len() != attempt_count {
            self.token_complete = false;
            self.cost_complete = false;
        }
        let coverage = |complete| {
            if has_records && complete {
                UsageCoverage::Complete
            } else {
                UsageCoverage::Partial
            }
        };
        let costs = self
            .costs_by_currency
            .into_iter()
            .map(|(currency, micros)| {
                Ok(CostAmount {
                    micros,
                    currency: hull_core::CurrencyCode::new(currency).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        self.token_total.cache_write_details = self
            .cache_write_details_complete
            .then_some(self.cache_write_details)
            .flatten();
        if !has_records {
            self.status = UsageStatus::Unknown;
        }
        Ok(SeatUsage {
            status: self.status,
            token_coverage: coverage(self.token_complete),
            tokens: (self.token_record_count > 0).then_some(self.token_total),
            cost_coverage: coverage(self.cost_complete),
            costs,
            catalog_revisions: self.catalog_revisions.into_iter().collect(),
        })
    }
}

fn aggregate_usage(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<SeatUsage, StoreError> {
    let attempt_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND r.owner_seat=?2",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    let attempt_count = usize::try_from(attempt_count)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if attempt_count == 0 {
        return Ok(SeatUsage {
            status: UsageStatus::Unknown,
            token_coverage: UsageCoverage::Unknown,
            tokens: None,
            cost_coverage: UsageCoverage::Unknown,
            costs: Vec::new(),
            catalog_revisions: Vec::new(),
        });
    }
    let mut statement = transaction.prepare(
        "SELECT u.payload_json FROM usage_records u JOIN runs r ON r.id=u.run_id WHERE r.project_id=?1 AND r.owner_seat=?2 ORDER BY u.run_id,u.attempt_id,u.report_key",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        row.get::<_, String>(0)
    })?;
    let mut usage = UsageAccumulator::new();
    let mut has_records = false;
    for row in rows {
        let record = serde_json::from_str::<UsageRecord>(&row?)?;
        usage.add_record(&record)?;
        has_records = true;
    }
    usage.finish(attempt_count, has_records)
}

fn less_certain_usage_status(current: UsageStatus, next: UsageStatus) -> UsageStatus {
    match (current, next) {
        (UsageStatus::Unknown, _) | (_, UsageStatus::Unknown) => UsageStatus::Unknown,
        (UsageStatus::Estimated, _) | (_, UsageStatus::Estimated) => UsageStatus::Estimated,
        _ => UsageStatus::ProviderReported,
    }
}

fn add_cache_write_details(
    current: CacheWriteDetails,
    next: CacheWriteDetails,
) -> Result<Option<CacheWriteDetails>, StoreError> {
    let sum = |left: Option<u64>, right: Option<u64>| -> Result<Option<u64>, StoreError> {
        left.zip(right)
            .map(|(left, right)| left.checked_add(right).ok_or(StoreError::MalformedRecord))
            .transpose()
    };
    match (current, next) {
        (
            CacheWriteDetails::Anthropic {
                cache_write_5m: first_short_window,
                cache_write_1h: first_long_window,
            },
            CacheWriteDetails::Anthropic {
                cache_write_5m: second_short_window,
                cache_write_1h: second_long_window,
            },
        ) => Ok(Some(CacheWriteDetails::Anthropic {
            cache_write_5m: sum(first_short_window, second_short_window)?,
            cache_write_1h: sum(first_long_window, second_long_window)?,
        })),
        (
            CacheWriteDetails::OpenAi {
                cache_write_30m: first_short_window,
                cache_write_12h: first_long_window,
            },
            CacheWriteDetails::OpenAi {
                cache_write_30m: second_short_window,
                cache_write_12h: second_long_window,
            },
        ) => Ok(Some(CacheWriteDetails::OpenAi {
            cache_write_30m: sum(first_short_window, second_short_window)?,
            cache_write_12h: sum(first_long_window, second_long_window)?,
        })),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod native_assistant_name_tests {
    use super::next_native_assistant_name;

    #[test]
    fn native_assistant_names_are_distinct_within_a_project() {
        assert_eq!(next_native_assistant_name(&[]), "Builder");
        assert_eq!(
            next_native_assistant_name(&["Builder".to_owned()]),
            "Builder 2"
        );
        assert_eq!(
            next_native_assistant_name(&[
                "Builder".to_owned(),
                "builder 2".to_owned(),
                "Seat".to_owned(),
            ]),
            "Builder 3"
        );
    }
}
