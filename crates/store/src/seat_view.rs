use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, CommandId, CommitReceipt,
    Deserialize, DomainEvent, EventCursor, Generation, OptionalExtension, ProjectId, RunId, Scope,
    SeatId, Serialize, Store, StoreError, TaskId, Timestamp, Transaction, TransactionBehavior,
    UsageRecord, UsageStatus, append_event, is_unexpired, params, parse_id,
    parse_seat_lifecycle_state, parse_timestamp, payload_hash, replay_receipt, save_receipt,
};
use hull_core::{
    CacheWriteDetails, CostAmount, DeliveryGuardState, DeliveryPolicy, ExecutionState,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, HeldDeliveryRecord,
    HeldDeliveryRetirementReason, HeldDeliverySource, LastActivity, QuiescenceState, SeatAttention,
    SeatDeliveryControl, SeatTaskSummary, SeatUsage, SeatView, SeatViewSnapshot, TokenUsage,
    UsageCoverage, ViewAvailability,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SEAT_VIEW_LIMIT: usize = 500;
const MAX_HELD_DELIVERY_PAGE_LIMIT: usize = 100;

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
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let cursor = current_event_cursor(&transaction, project)?;
            let count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM seats WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let seat_count = usize::try_from(count).map_err(|_| StoreError::MalformedRecord)?;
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
                    &transaction,
                    project,
                    seat,
                    name,
                    observed_at,
                )?);
            }
            drop(statement);
            transaction.commit()?;
            Ok(SeatViewSnapshot {
                project,
                cursor,
                observed_at,
                availability: ViewAvailability::Available(()),
                seats,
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
            let next_revision = revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let revision_sql = i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?;
            transaction.execute(
                "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,?3,?4) ON CONFLICT(project_id,seat_id) DO UPDATE SET desired_policy=excluded.desired_policy,control_revision=excluded.control_revision",
                params![project.to_string(), seat.to_string(), policy_text(policy), revision_sql],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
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
                            i64::try_from(generation.get()).map_err(|_| StoreError::MalformedRecord)
                        })
                        .transpose()?,
                    record.source.command.to_string(),
                    created_at_text,
                    i64::try_from(control_revision).map_err(|_| StoreError::MalformedRecord)?,
                    record_json,
                ],
            )?;
            let scope = Scope::new(record.project, None, None)
                .map_err(|_| StoreError::MalformedRecord)?;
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
            if u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)? != expected_revision {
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
                    i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?,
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
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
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
                    i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?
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
}

fn validate_project_seat(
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

fn validate_expected_generation(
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
        Generation::new(u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?)
            .map_err(|_| StoreError::MalformedRecord)?,
    ))
}

fn current_control_revision(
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
    u64::try_from(revision.unwrap_or(0)).map_err(|_| StoreError::MalformedRecord)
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
    Ok(EventCursor::new(
        u64::try_from(cursor).map_err(|_| StoreError::MalformedRecord)?,
    ))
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

fn timestamp_text(timestamp: Timestamp) -> String {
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
                u64::try_from(held_count).map_err(|_| StoreError::MalformedRecord)?,
            ),
            reason: None,
        },
    })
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
                    currency: hull_core::CurrencyCode::new(currency)
                        .map_err(|_| StoreError::MalformedRecord)?,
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
    let attempt_count = usize::try_from(attempt_count).map_err(|_| StoreError::MalformedRecord)?;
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
