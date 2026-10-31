use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, CommandId, CommitReceipt,
    ContentHash, ControlHolderId, Deserialize, DomainEvent, EventCursor, Generation,
    OptionalExtension, ProjectId, RunId, Scope, SeatId, Serialize, Store, StoreError, TaskId,
    Timestamp, Transaction, TransactionBehavior, UsageRecord, UsageStatus, append_event,
    is_unexpired, lifecycle, params, parse_id, parse_seat_lifecycle_state, parse_timestamp,
    payload_hash, replay_receipt, save_receipt,
};
use hull_core::{
    CacheWriteDetails, CostAmount, DeliveryGuardState, DeliveryPolicy, ExecutionState,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, HeldDeliveryRecord,
    HeldDeliveryRetirementReason, HeldDeliverySource, LastActivity, QuiescenceState, SeatAttention,
    SeatControlOutcome, SeatControlReason, SeatDeliveryControl, SeatTaskSummary, SeatUsage,
    SeatView, SeatViewSnapshot, TerminalReason, TokenUsage, TranscriptCursor, TranscriptPage,
    TranscriptRecord, UsageCoverage, ViewAvailability,
};
use std::collections::{BTreeMap, BTreeSet};

mod control;
mod delivery;
mod queries;
mod run_queries;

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

// The caller's transaction and project/seat IDs are the complete blocker-check context.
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

#[allow(
    clippy::too_many_arguments,
    reason = "Keep each seat-control event field explicit at the transaction boundary."
)]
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
    let (usage, _) = aggregate_usage(transaction, project, seat, false)?;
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

pub(super) fn ensure_project_active(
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
    let created_at = Timestamp::now();
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![
            seat.to_string(),
            project.to_string(),
            name,
            role,
            timestamp_text(created_at)
        ],
    )?;
    lifecycle::initialize_seat_lifecycle(transaction, project, seat, created_at)?;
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
    cache_completeness: CacheUsageCompleteness,
    cache_write_details: Option<CacheWriteDetails>,
}

struct CacheUsageCompleteness {
    read: bool,
    write: bool,
    write_details: bool,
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
            cache_completeness: CacheUsageCompleteness {
                read: true,
                write: true,
                write_details: true,
            },
            cache_write_details: None,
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
            if let Some(cache_read) = tokens.cache_read {
                let total = self.token_total.cache_read.unwrap_or_default();
                self.token_total.cache_read = Some(
                    total
                        .checked_add(cache_read)
                        .ok_or(StoreError::MalformedRecord)?,
                );
            } else {
                self.cache_completeness.read = false;
            }
            if let Some(cache_write) = tokens.cache_write {
                let total = self.token_total.cache_write.unwrap_or_default();
                self.token_total.cache_write = Some(
                    total
                        .checked_add(cache_write)
                        .ok_or(StoreError::MalformedRecord)?,
                );
            } else {
                self.cache_completeness.write = false;
            }
            self.token_record_count += 1;
            self.cache_write_details = match (self.cache_write_details, tokens.cache_write_details)
            {
                (None, Some(details)) if self.cache_completeness.write_details => Some(details),
                (Some(current), Some(details)) if self.cache_completeness.write_details => {
                    if let Some(total) = add_cache_write_details(current, details)? {
                        Some(total)
                    } else {
                        self.cache_completeness.write_details = false;
                        None
                    }
                }
                _ => {
                    self.cache_completeness.write_details = false;
                    None
                }
            };
        } else {
            self.token_complete = false;
            self.cache_completeness.read = false;
            self.cache_completeness.write = false;
            self.cache_completeness.write_details = false;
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
            self.cache_completeness.read = false;
            self.cache_completeness.write = false;
            self.cache_completeness.write_details = false;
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
            .cache_completeness
            .write_details
            .then_some(self.cache_write_details)
            .flatten();
        if !self.cache_completeness.read {
            self.token_total.cache_read = None;
        }
        if !self.cache_completeness.write {
            self.token_total.cache_write = None;
        }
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

pub(crate) fn aggregate_usage(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    include_latest_completed: bool,
) -> Result<(SeatUsage, Option<UsageRecord>), StoreError> {
    let attempt_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND r.owner_seat=?2",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    let attempt_count = usize::try_from(attempt_count)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if attempt_count == 0 {
        return Ok((
            SeatUsage {
                status: UsageStatus::Unknown,
                token_coverage: UsageCoverage::Unknown,
                tokens: None,
                cost_coverage: UsageCoverage::Unknown,
                costs: Vec::new(),
                catalog_revisions: Vec::new(),
            },
            None,
        ));
    }
    let mut statement = transaction.prepare(
        "SELECT u.payload_json FROM usage_records u JOIN runs r ON r.id=u.run_id WHERE r.project_id=?1 AND r.owner_seat=?2 ORDER BY u.run_id,u.attempt_id,u.report_key",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        row.get::<_, String>(0)
    })?;
    let mut usage = UsageAccumulator::new();
    let mut has_records = false;
    let mut latest_completed = None;
    for row in rows {
        let record = serde_json::from_str::<UsageRecord>(&row?)?;
        usage.add_record(&record)?;
        if include_latest_completed && record.terminal_reason == TerminalReason::Completed {
            // The query is ordered by the same composite keys as latest_completed, ascending.
            latest_completed = Some(record);
        }
        has_records = true;
    }
    Ok((usage.finish(attempt_count, has_records)?, latest_completed))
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
