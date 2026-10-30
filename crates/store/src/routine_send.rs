use super::{
    Actor, CommandId, CommitReceipt, HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryRecord,
    ProjectId, ProjectOperationRef, SeatId, SeatMessageAdmissionInput, Store, StoreError,
    Timestamp, parse_timestamp, payload_hash, timestamp_text,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

/// Maximum serialized immutable routine-send payload accepted by the Store.
pub const MAX_ROUTINE_SEND_PAYLOAD_BYTES: usize = 1_048_576;
/// Maximum number of unresolved routine-send records returned in one page.
pub const MAX_ROUTINE_SEND_PAGE_SIZE: usize = 50;

/// Versioned immutable route and request snapshot supplied by Runtime.
///
/// The Store retains the payload for unresolved requests without automatic expiry. After
/// admission or retirement it scrubs the payload and held message, retaining commitments and
/// receipts for safe replay until project deletion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BeginRoutineSendInput {
    /// Stable parent operation ID reused across retries and process restarts.
    pub operation_id: CommandId,
    /// Serialization schema for `payload_json`.
    pub payload_version: u32,
    /// Deterministically serialized Runtime payload, including every stable child ID.
    pub payload_json: String,
    /// Store-native child command identities and canonical input hashes, frozen with the payload.
    pub bindings: RoutineSendBindings,
}

/// Route-specific Store transaction commitments frozen before side effects begin.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineSendBindings {
    /// Present only for the `NewWork` route, paired with `generate`.
    pub create_work: Option<RoutineSendStageBinding>,
    /// Present only for the `ActiveTask` message route. Its single atomic admission may record
    /// either a Held receipt or a Generate receipt.
    pub held: Option<RoutineSendStageBinding>,
    /// Present only for the `NewWork` route after `CreateWork` has committed.
    pub generate: Option<RoutineSendStageBinding>,
}

/// Stable command identity and canonical Store input hash for one stage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineSendStageBinding {
    pub command_id: CommandId,
    pub input_hash: String,
    /// Exact user message and held-delivery identity for an `ActiveTask` route.
    pub held_message: Option<SeatMessageAdmissionInput>,
    /// Target seat for the `ActiveTask` held message.
    pub held_seat: Option<SeatId>,
}

/// Persisted stage of a routine-send operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineSendStage {
    /// The immutable request and its replay identifiers were committed before side effects.
    IntentRecorded,
    /// Store created the work/task receipt. This is not a delivery receipt.
    WorkCreated,
    /// Store durably recorded a held message, not a provider dispatch.
    Held,
    /// Store admitted Generate and recorded its receipt. This does not assert provider delivery.
    GenerateAdmitted,
    /// The held message was explicitly retired. This does not mean it was delivered; retrying
    /// requires a new routine-send operation and delivery identity.
    Retired,
}

impl RoutineSendStage {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::IntentRecorded => "intent_recorded",
            Self::WorkCreated => "work_created",
            Self::Held => "held",
            Self::GenerateAdmitted => "generate_admitted",
            Self::Retired => "retired",
        }
    }

    fn parse(value: &str) -> Result<Self, StoreError> {
        match value {
            "intent_recorded" => Ok(Self::IntentRecorded),
            "work_created" => Ok(Self::WorkCreated),
            "held" => Ok(Self::Held),
            "generate_admitted" => Ok(Self::GenerateAdmitted),
            "retired" => Ok(Self::Retired),
            _ => Err(StoreError::MalformedRecord),
        }
    }
}

/// Immutable intent identity supplied to a stage-producing Store transaction.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoutineSendStageGuard<'a> {
    pub operation_id: CommandId,
    pub payload_hash: &'a str,
    pub command_id: CommandId,
    pub input_hash: &'a str,
    pub stage: RoutineSendStage,
    pub held_delivery: Option<HeldDeliveryId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RoutineHeldResolution {
    GenerateAdmitted,
    Retired,
}

struct RoutineHeldDeliveryRow {
    stage: String,
    bindings_json: String,
    held_receipt_json: Option<String>,
    generate_receipt_json: Option<String>,
    retirement_receipt_json: Option<String>,
}

struct RoutineHeldResolutionUpdate<'a> {
    project: ProjectId,
    delivery: HeldDeliveryId,
    current_stage: &'a str,
    next_stage: RoutineSendStage,
    receipt_column: &'static str,
    existing_receipt_json: Option<&'a str>,
    bindings_json: &'a str,
    receipt: &'a CommitReceipt,
}

struct ValidatedRoutineHeldRecord {
    record: HeldDeliveryRecord,
    expected: SeatMessageAdmissionInput,
    seat: SeatId,
}

fn load_routine_held_delivery_row(
    transaction: &Transaction<'_>,
    project: ProjectId,
    delivery: HeldDeliveryId,
) -> Result<Option<RoutineHeldDeliveryRow>, StoreError> {
    transaction
        .query_row(
            "SELECT stage,bindings_json,held_receipt_json,generate_receipt_json,
                    retirement_receipt_json
             FROM routine_send_operations WHERE project_id=?1 AND held_delivery_id=?2",
            params![project.to_string(), delivery.to_string()],
            |row| {
                Ok(RoutineHeldDeliveryRow {
                    stage: row.get(0)?,
                    bindings_json: row.get(1)?,
                    held_receipt_json: row.get(2)?,
                    generate_receipt_json: row.get(3)?,
                    retirement_receipt_json: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(StoreError::from)
}

fn persist_routine_held_resolution(
    transaction: &Transaction<'_>,
    update: &RoutineHeldResolutionUpdate<'_>,
) -> Result<(), StoreError> {
    if update.current_stage == update.next_stage.as_str() {
        let existing: CommitReceipt = update
            .existing_receipt_json
            .ok_or(StoreError::MalformedRecord)
            .and_then(|json| serde_json::from_str(json).map_err(StoreError::from))?;
        return if existing == *update.receipt {
            Ok(())
        } else {
            Err(StoreError::CommandPayloadConflict)
        };
    }
    if update.current_stage != RoutineSendStage::Held.as_str()
        || update.existing_receipt_json.is_some()
    {
        return Err(StoreError::InvalidTransition);
    }
    let sanitized_bindings = redacted_bindings_json(update.bindings_json)?;
    let sql = format!(
        "UPDATE routine_send_operations SET stage=?1,{}=?2,
            payload_json=NULL,bindings_json=?3,updated_at=?4
         WHERE project_id=?5 AND held_delivery_id=?6 AND stage='held'",
        update.receipt_column
    );
    let changed = transaction.execute(
        &sql,
        params![
            update.next_stage.as_str(),
            serde_json::to_string(update.receipt)?,
            sanitized_bindings,
            timestamp_text(Timestamp::now()),
            update.project.to_string(),
            update.delivery.to_string(),
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_routine_held_record(
    transaction: &Transaction<'_>,
    project: ProjectId,
    delivery: HeldDeliveryId,
    row: &RoutineHeldDeliveryRow,
) -> Result<ValidatedRoutineHeldRecord, StoreError> {
    let bindings: RoutineSendBindings = serde_json::from_str(&row.bindings_json)?;
    let binding = bindings.held.as_ref().ok_or(StoreError::MalformedRecord)?;
    let seat = binding.held_seat.ok_or(StoreError::MalformedRecord)?;
    let held_receipt: CommitReceipt = row
        .held_receipt_json
        .as_deref()
        .ok_or(StoreError::MalformedRecord)
        .and_then(|json| serde_json::from_str(json).map_err(StoreError::from))?;
    if held_receipt.command_id != binding.command_id {
        return Err(StoreError::MalformedRecord);
    }
    let record_json: Option<String> = transaction
        .query_row(
            "SELECT record_json FROM held_deliveries WHERE id=?1 AND project_id=?2 AND seat_id=?3",
            params![delivery.to_string(), project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(record_json) = record_json else {
        return Err(StoreError::HeldDeliveryNotFound);
    };
    let record: HeldDeliveryRecord = serde_json::from_str(&record_json)?;
    if record.id != delivery
        || record.project != project
        || record.seat != seat
        || record.source.actor != Actor::User
        || record.source.command != binding.command_id
    {
        return Err(StoreError::CommandPayloadConflict);
    }
    let expected = if let Some(expected) = binding.held_message.as_ref() {
        if expected.delivery != delivery
            || expected.source.actor != Actor::User
            || expected.source.command != binding.command_id
            || record.original_generation != expected.expected_generation
            || record.control_revision != expected.expected_control_revision
            || record.source != expected.source
            || record.payload != expected.payload
        {
            return Err(StoreError::CommandPayloadConflict);
        }
        expected.clone()
    } else {
        let receipt_json = match row.stage.as_str() {
            "generate_admitted" => row.generate_receipt_json.as_deref(),
            "retired" => row.retirement_receipt_json.as_deref(),
            _ => return Err(StoreError::MalformedRecord),
        };
        let receipt_json = receipt_json.ok_or(StoreError::MalformedRecord)?;
        let resolution_receipt: CommitReceipt = serde_json::from_str(receipt_json)?;
        match (&record.disposition, row.stage.as_str()) {
            (HeldDeliveryDisposition::Submitted { new_command, .. }, "generate_admitted")
                if *new_command == resolution_receipt.command_id => {}
            (HeldDeliveryDisposition::Retired { command, .. }, "retired")
                if *command == resolution_receipt.command_id => {}
            _ => return Err(StoreError::CommandPayloadConflict),
        }
        // Terminal replay is validated by the authoritative held record and stored receipts.
        let expected = SeatMessageAdmissionInput {
            delivery,
            expected_generation: None,
            expected_control_revision: 0,
            source: super::HeldDeliverySource {
                actor: Actor::User,
                command: binding.command_id,
            },
            payload: record.payload.clone(),
        };
        return Ok(ValidatedRoutineHeldRecord {
            record,
            expected,
            seat,
        });
    };
    Ok(ValidatedRoutineHeldRecord {
        record,
        expected,
        seat,
    })
}

fn redacted_bindings_json(bindings_json: &str) -> Result<String, StoreError> {
    let mut bindings: RoutineSendBindings = serde_json::from_str(bindings_json)?;
    if let Some(held) = bindings.held.as_mut() {
        held.held_message = None;
    }
    serde_json::to_string(&bindings).map_err(StoreError::from)
}

/// Reconciles a routine-held message with its authoritative Store transition in the same
/// transaction that submitted or retired the held delivery. Unlinked generic deliveries are
/// intentionally unaffected.
pub(crate) fn reconcile_routine_held_delivery(
    transaction: &Transaction<'_>,
    project: ProjectId,
    delivery: HeldDeliveryId,
    receipt: &CommitReceipt,
    resolution: RoutineHeldResolution,
    expected_admission: Option<&super::HeldGenerateAdmission>,
) -> Result<(), StoreError> {
    let Some(row) = load_routine_held_delivery_row(transaction, project, delivery)? else {
        return Ok(());
    };
    let validated = validate_routine_held_record(transaction, project, delivery, &row)?;
    if let Some(expected_admission) = expected_admission
        && (expected_admission.project != project
            || expected_admission.delivery != delivery
            || expected_admission.seat != validated.seat
            || expected_admission.payload != validated.expected.payload)
    {
        return Err(StoreError::CommandPayloadConflict);
    }
    let (next_stage, receipt_column, expected_command) =
        match (resolution, validated.record.disposition) {
            (
                RoutineHeldResolution::GenerateAdmitted,
                HeldDeliveryDisposition::Submitted { new_command, .. },
            ) => (
                RoutineSendStage::GenerateAdmitted,
                "generate_receipt_json",
                new_command,
            ),
            (RoutineHeldResolution::Retired, HeldDeliveryDisposition::Retired { command, .. }) => (
                RoutineSendStage::Retired,
                "retirement_receipt_json",
                command,
            ),
            _ => return Err(StoreError::InvalidTransition),
        };
    if expected_command != receipt.command_id {
        return Err(StoreError::CommandPayloadConflict);
    }
    if let Some(expected_admission) = expected_admission {
        let expected_revision = expected_admission
            .expected_delivery_revision
            .checked_add(1)
            .ok_or(StoreError::MalformedRecord)?;
        if resolution != RoutineHeldResolution::GenerateAdmitted
            || validated.record.revision != expected_revision
        {
            return Err(StoreError::RevisionConflict);
        }
    }
    let existing_receipt_json = match resolution {
        RoutineHeldResolution::GenerateAdmitted => row.generate_receipt_json.as_deref(),
        RoutineHeldResolution::Retired => row.retirement_receipt_json.as_deref(),
    };
    persist_routine_held_resolution(
        transaction,
        &RoutineHeldResolutionUpdate {
            project,
            delivery,
            current_stage: &row.stage,
            next_stage,
            receipt_column,
            existing_receipt_json,
            bindings_json: &row.bindings_json,
            receipt,
        },
    )
}

/// Checks the immutable intent and advances it in the caller's transaction, alongside the
/// authoritative work or admission receipt.
pub(crate) fn advance_routine_send(
    transaction: &Transaction<'_>,
    project: ProjectId,
    guard: RoutineSendStageGuard<'_>,
    next_stage: RoutineSendStage,
    receipt: &CommitReceipt,
) -> Result<(), StoreError> {
    let existing: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT payload_hash,stage,bindings_json,held_delivery_id FROM routine_send_operations
             WHERE operation_id=?1 AND project_id=?2",
            params![guard.operation_id.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((payload_hash, stage, bindings_json, held_delivery_id)) = existing else {
        return Err(StoreError::RoutineSendIntentNotFound);
    };
    if payload_hash != guard.payload_hash {
        return Err(StoreError::CommandPayloadConflict);
    }
    if receipt.command_id != guard.command_id {
        return Err(StoreError::CommandPayloadConflict);
    }
    validate_stage_binding(
        &serde_json::from_str(&bindings_json)?,
        guard,
        held_delivery_id.as_deref(),
    )?;
    if !routine_stage_transition_allowed(&stage, guard.stage, next_stage) {
        return Err(StoreError::InvalidRoutineSendIntent);
    }
    persist_routine_send_stage(
        transaction,
        project,
        guard,
        next_stage,
        &serde_json::to_string(receipt)?,
        &bindings_json,
    )
}

fn routine_stage_transition_allowed(
    current: &str,
    requested: RoutineSendStage,
    next: RoutineSendStage,
) -> bool {
    matches!(
        (current, requested, next),
        (
            "intent_recorded",
            RoutineSendStage::WorkCreated,
            RoutineSendStage::WorkCreated
        ) | (
            "intent_recorded",
            RoutineSendStage::Held,
            RoutineSendStage::Held | RoutineSendStage::GenerateAdmitted,
        ) | (
            "work_created",
            RoutineSendStage::GenerateAdmitted,
            RoutineSendStage::GenerateAdmitted,
        ) | (
            "held",
            RoutineSendStage::Held,
            RoutineSendStage::GenerateAdmitted
        )
    )
}

fn persist_routine_send_stage(
    transaction: &Transaction<'_>,
    project: ProjectId,
    guard: RoutineSendStageGuard<'_>,
    next_stage: RoutineSendStage,
    receipt_json: &str,
    bindings_json: &str,
) -> Result<(), StoreError> {
    match next_stage {
        RoutineSendStage::WorkCreated => {
            transaction.execute(
                "UPDATE routine_send_operations SET stage='work_created',work_receipt_json=?1,
                    updated_at=?2 WHERE operation_id=?3 AND project_id=?4 AND payload_hash=?5",
                params![
                    receipt_json,
                    timestamp_text(Timestamp::now()),
                    guard.operation_id.to_string(),
                    project.to_string(),
                    guard.payload_hash,
                ],
            )?;
        }
        RoutineSendStage::Held | RoutineSendStage::GenerateAdmitted => {
            let (stage_column, receipt_column) = match next_stage {
                RoutineSendStage::Held => ("held", "held_receipt_json"),
                RoutineSendStage::GenerateAdmitted => {
                    ("generate_admitted", "generate_receipt_json")
                }
                _ => return Err(StoreError::InvalidRoutineSendIntent),
            };
            let (payload_update, sanitized_bindings) =
                if next_stage == RoutineSendStage::GenerateAdmitted {
                    (
                        ",payload_json=NULL,bindings_json=?3",
                        Some(redacted_bindings_json(bindings_json)?),
                    )
                } else {
                    ("", None)
                };
            let updated_at_index = if sanitized_bindings.is_some() {
                "?4"
            } else {
                "?3"
            };
            let operation_index = if sanitized_bindings.is_some() {
                "?5"
            } else {
                "?4"
            };
            let project_index = if sanitized_bindings.is_some() {
                "?6"
            } else {
                "?5"
            };
            let hash_index = if sanitized_bindings.is_some() {
                "?7"
            } else {
                "?6"
            };
            let sql = format!(
                "UPDATE routine_send_operations SET stage=?1,{receipt_column}=?2{payload_update},
                    updated_at={updated_at_index} WHERE operation_id={operation_index}
                    AND project_id={project_index} AND payload_hash={hash_index}"
            );
            if let Some(sanitized_bindings) = sanitized_bindings {
                transaction.execute(
                    &sql,
                    params![
                        stage_column,
                        receipt_json,
                        sanitized_bindings,
                        timestamp_text(Timestamp::now()),
                        guard.operation_id.to_string(),
                        project.to_string(),
                        guard.payload_hash,
                    ],
                )?;
                return Ok(());
            }
            transaction.execute(
                &sql,
                params![
                    stage_column,
                    receipt_json,
                    timestamp_text(Timestamp::now()),
                    guard.operation_id.to_string(),
                    project.to_string(),
                    guard.payload_hash,
                ],
            )?;
        }
        RoutineSendStage::Retired | RoutineSendStage::IntentRecorded => {
            return Err(StoreError::InvalidRoutineSendIntent);
        }
    }
    Ok(())
}

pub(crate) fn validate_routine_send_stage(
    transaction: &Transaction<'_>,
    project: ProjectId,
    guard: RoutineSendStageGuard<'_>,
    allowed_stages: &[RoutineSendStage],
) -> Result<RoutineSendStage, StoreError> {
    let row: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT payload_hash,stage,bindings_json,held_delivery_id FROM routine_send_operations
             WHERE operation_id=?1 AND project_id=?2",
            params![guard.operation_id.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((stored_hash, stage, bindings_json, held_delivery_id)) = row else {
        return Err(StoreError::RoutineSendIntentNotFound);
    };
    if stored_hash != guard.payload_hash {
        return Err(StoreError::CommandPayloadConflict);
    }
    validate_stage_binding(
        &serde_json::from_str(&bindings_json)?,
        guard,
        held_delivery_id.as_deref(),
    )?;
    let stage = RoutineSendStage::parse(&stage)?;
    if !allowed_stages.contains(&stage) {
        return Err(StoreError::InvalidRoutineSendIntent);
    }
    Ok(stage)
}

fn validate_stage_binding(
    bindings: &RoutineSendBindings,
    guard: RoutineSendStageGuard<'_>,
    held_delivery_id: Option<&str>,
) -> Result<(), StoreError> {
    let binding = match guard.stage {
        RoutineSendStage::WorkCreated => bindings.create_work.as_ref(),
        RoutineSendStage::Held => bindings.held.as_ref(),
        RoutineSendStage::GenerateAdmitted => bindings.generate.as_ref(),
        RoutineSendStage::Retired | RoutineSendStage::IntentRecorded => None,
    }
    .ok_or(StoreError::InvalidRoutineSendIntent)?;
    if binding.command_id != guard.command_id || binding.input_hash != guard.input_hash {
        return Err(StoreError::CommandPayloadConflict);
    }
    let stored_delivery = held_delivery_id
        .map(super::parse_id::<HeldDeliveryId>)
        .transpose()?;
    if stored_delivery != guard.held_delivery
        || binding
            .held_message
            .as_ref()
            .is_some_and(|message| Some(message.delivery) != guard.held_delivery)
    {
        return Err(StoreError::CommandPayloadConflict);
    }
    Ok(())
}

fn valid_input_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct RoutineSendBeginPlan {
    bindings_json: String,
    payload_hash: String,
    held_delivery_id: Option<String>,
}

fn validate_routine_send_begin(
    project: ProjectId,
    payload_version: u32,
    payload_json: &str,
    bindings: &RoutineSendBindings,
) -> Result<RoutineSendBeginPlan, StoreError> {
    let bindings_json = serde_json::to_string(bindings)?;
    let new_work_route =
        bindings.create_work.is_some() && bindings.held.is_none() && bindings.generate.is_some();
    let active_task_route =
        bindings.create_work.is_none() && bindings.held.is_some() && bindings.generate.is_none();
    let malformed_binding =
        [
            bindings.create_work.as_ref(),
            bindings.held.as_ref(),
            bindings.generate.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|binding| !valid_input_hash(&binding.input_hash))
            || bindings.create_work.as_ref().is_some_and(|binding| {
                binding.held_message.is_some() || binding.held_seat.is_some()
            })
            || bindings.generate.as_ref().is_some_and(|binding| {
                binding.held_message.is_some() || binding.held_seat.is_some()
            })
            || bindings.held.as_ref().is_some_and(|binding| {
                binding.held_message.as_ref().is_none_or(|message| {
                    message.delivery.as_uuid().is_nil()
                        || message.source.command != binding.command_id
                        || message.source.actor != Actor::User
                }) || binding.held_seat.is_none()
            })
            || (new_work_route
                && bindings
                    .create_work
                    .as_ref()
                    .map(|binding| binding.command_id)
                    == bindings.generate.as_ref().map(|binding| binding.command_id));
    if payload_version != 1
        || payload_json.is_empty()
        || payload_json.len() + bindings_json.len() > MAX_ROUTINE_SEND_PAYLOAD_BYTES
        || !serde_json::from_str::<serde_json::Value>(payload_json)?.is_object()
        || !(new_work_route || active_task_route)
        || malformed_binding
    {
        return Err(StoreError::InvalidRoutineSendIntent);
    }
    let hash = payload_hash(
        "routine_send.intent.v1",
        &(project, payload_version, payload_json, &bindings_json),
    )?
    .as_str()
    .to_owned();
    let held_delivery_id = bindings
        .held
        .as_ref()
        .and_then(|binding| binding.held_message.as_ref())
        .map(|message| message.delivery.to_string());
    Ok(RoutineSendBeginPlan {
        bindings_json,
        payload_hash: hash,
        held_delivery_id,
    })
}

fn ensure_routine_child_commands_available(
    transaction: &Transaction<'_>,
    bindings: &RoutineSendBindings,
) -> Result<(), StoreError> {
    for command_id in [
        bindings.create_work.as_ref(),
        bindings.held.as_ref(),
        bindings.generate.as_ref(),
    ]
    .into_iter()
    .flatten()
    .map(|binding| binding.command_id.to_string())
    {
        let receipt_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM receipts WHERE command_id=?1)",
            [&command_id],
            |row| row.get(0),
        )?;
        let collision: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM routine_send_command_reservations WHERE command_id=?1)",
            [&command_id],
            |row| row.get(0),
        )?;
        if receipt_exists || collision {
            return Err(StoreError::CommandPayloadConflict);
        }
    }
    Ok(())
}

/// Ensures ordinary Store commands cannot consume child command IDs already frozen by a
/// routine-send intent. A routine stage may use its own reservation only after its transaction
/// has validated the operation and exact stage binding.
pub(crate) fn validate_receipt_command_reservation(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    allowed_operation: Option<CommandId>,
) -> Result<(), StoreError> {
    let reserved_by: Option<String> = transaction
        .query_row(
            "SELECT operation_id FROM routine_send_command_reservations WHERE command_id=?1",
            [command_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let reserved_by = reserved_by
        .as_deref()
        .map(super::parse_id::<CommandId>)
        .transpose()?;
    match (reserved_by, allowed_operation) {
        (Some(owner), Some(allowed)) if owner == allowed => Ok(()),
        (None, None) => Ok(()),
        (Some(_), _) | (None, Some(_)) => Err(StoreError::CommandPayloadConflict),
    }
}

fn ensure_routine_held_delivery_available(
    transaction: &Transaction<'_>,
    delivery_id: Option<&str>,
) -> Result<(), StoreError> {
    let Some(delivery_id) = delivery_id else {
        return Ok(());
    };
    let already_recorded: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1)",
        [delivery_id],
        |row| row.get(0),
    )?;
    let already_reserved: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM routine_send_operations WHERE held_delivery_id=?1)",
        [delivery_id],
        |row| row.get(0),
    )?;
    if already_recorded || already_reserved {
        return Err(StoreError::HeldDeliveryConflict);
    }
    Ok(())
}

fn insert_routine_send_intent(
    transaction: &Transaction<'_>,
    project: ProjectId,
    operation_id: CommandId,
    payload_version: u32,
    payload_json: &str,
    bindings: &RoutineSendBindings,
    plan: &RoutineSendBeginPlan,
) -> Result<RoutineSendIntent, StoreError> {
    ensure_routine_child_commands_available(transaction, bindings)?;
    ensure_routine_held_delivery_available(transaction, plan.held_delivery_id.as_deref())?;
    transaction.execute(
        "INSERT INTO routine_send_operations(
            operation_id,project_id,payload_version,payload_json,payload_hash,bindings_json,
            held_delivery_id,stage,created_at,updated_at
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,'intent_recorded',?8,?8)",
        params![
            operation_id.to_string(),
            project.to_string(),
            i64::from(payload_version),
            payload_json,
            plan.payload_hash,
            plan.bindings_json,
            plan.held_delivery_id,
            timestamp_text(Timestamp::now()),
        ],
    )?;
    for binding in [
        bindings.create_work.as_ref(),
        bindings.held.as_ref(),
        bindings.generate.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        transaction.execute(
            "INSERT INTO routine_send_command_reservations(command_id,operation_id)
             VALUES(?1,?2)",
            params![binding.command_id.to_string(), operation_id.to_string()],
        )?;
    }
    load_routine_send(transaction, project, operation_id)?.ok_or(StoreError::MalformedRecord)
}

/// Authorized view of one immutable routine-send operation and its authoritative Store receipts.
/// Unresolved payloads remain available for recovery; terminal payloads are redacted while
/// commitments and receipts remain available for exact replay until project deletion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoutineSendIntent {
    pub operation_id: CommandId,
    pub project: ProjectId,
    pub payload_version: u32,
    pub payload: RoutineSendPayload,
    pub payload_hash: String,
    pub stage: RoutineSendStage,
    /// Present after `CreateWork` commits; never means the lead received the request.
    pub work_receipt: Option<CommitReceipt>,
    /// Present after a Held delivery is recorded; it does not prove provider dispatch.
    pub held_receipt: Option<CommitReceipt>,
    /// Present after Generate admission commits; it does not prove provider delivery.
    pub generate_receipt: Option<CommitReceipt>,
    /// Receipt proving the held item was explicitly retired, not delivered.
    pub retirement_receipt: Option<CommitReceipt>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Recoverable request content, or a terminal record whose sensitive payload was scrubbed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RoutineSendPayload {
    /// Full immutable DTO and stage manifest, present only while the operation is unresolved.
    Recoverable {
        payload_json: String,
        bindings: Box<RoutineSendBindings>,
    },
    /// Terminal operation retains commitments and receipts but no dispatch-reconstructable data.
    Redacted,
}

/// Stable cursor for listing unresolved intents in one project.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoutineSendCursor {
    /// Monotonic insertion sequence, stable across tied timestamps and clock adjustments.
    pub sequence: i64,
}

/// Bounded page of unresolved routine-send records.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoutineSendPage {
    pub items: Vec<RoutineSendIntent>,
    /// True when another page was present at this query's read boundary.
    pub has_more: bool,
    pub next: Option<RoutineSendCursor>,
}

struct RoutineSendDbRow {
    operation_id: String,
    project: String,
    payload_version: i64,
    payload_json: Option<String>,
    payload_hash: String,
    bindings_json: String,
    stage: String,
    work_receipt_json: Option<String>,
    held_receipt_json: Option<String>,
    generate_receipt_json: Option<String>,
    retirement_receipt_json: Option<String>,
    created_at: String,
    updated_at: String,
    sequence: i64,
}

impl RoutineSendDbRow {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            operation_id: row.get(0)?,
            project: row.get(1)?,
            payload_version: row.get(2)?,
            payload_json: row.get(3)?,
            payload_hash: row.get(4)?,
            bindings_json: row.get(5)?,
            stage: row.get(6)?,
            work_receipt_json: row.get(7)?,
            held_receipt_json: row.get(8)?,
            generate_receipt_json: row.get(9)?,
            retirement_receipt_json: row.get(10)?,
            created_at: row.get(11)?,
            updated_at: row.get(12)?,
            sequence: row.get(13)?,
        })
    }
}

fn routine_send_record(row: RoutineSendDbRow) -> Result<RoutineSendIntent, StoreError> {
    let stage = RoutineSendStage::parse(&row.stage)?;
    let bindings: RoutineSendBindings = serde_json::from_str(&row.bindings_json)?;
    let terminal = matches!(
        stage,
        RoutineSendStage::GenerateAdmitted | RoutineSendStage::Retired
    );
    let payload = match row.payload_json {
        Some(payload_json) if !terminal => RoutineSendPayload::Recoverable {
            payload_json,
            bindings: Box::new(bindings),
        },
        None if terminal
            && bindings
                .held
                .as_ref()
                .is_none_or(|held| held.held_message.is_none()) =>
        {
            RoutineSendPayload::Redacted
        }
        _ => return Err(StoreError::MalformedRecord),
    };
    Ok(RoutineSendIntent {
        operation_id: super::parse_id(&row.operation_id)?,
        project: super::parse_id(&row.project)?,
        payload_version: u32::try_from(row.payload_version)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        payload,
        payload_hash: row.payload_hash,
        stage,
        work_receipt: row
            .work_receipt_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        held_receipt: row
            .held_receipt_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        generate_receipt: row
            .generate_receipt_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        retirement_receipt: row
            .retirement_receipt_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        created_at: parse_timestamp(&row.created_at)?,
        updated_at: parse_timestamp(&row.updated_at)?,
    })
}

const ROUTINE_SEND_SELECT: &str = "SELECT operation_id,project_id,payload_version,payload_json,
    payload_hash,bindings_json,stage,work_receipt_json,held_receipt_json,generate_receipt_json,
    retirement_receipt_json,created_at,updated_at,sequence
    FROM routine_send_operations";

fn load_routine_send(
    transaction: &Transaction<'_>,
    project: ProjectId,
    operation_id: CommandId,
) -> Result<Option<RoutineSendIntent>, StoreError> {
    let raw: Option<RoutineSendDbRow> = transaction
        .query_row(
            &format!("{ROUTINE_SEND_SELECT} WHERE project_id=?1 AND operation_id=?2"),
            params![project.to_string(), operation_id.to_string()],
            RoutineSendDbRow::read,
        )
        .optional()?;
    raw.map(routine_send_record).transpose()
}

impl Store {
    /// Durably records an immutable routine-send plan before any work or delivery side effect.
    /// Exact retries return the existing stage. Reusing the operation ID for a changed payload
    /// fails with `CommandPayloadConflict`.
    ///
    /// # Errors
    /// Returns an error if the request is malformed, the operation ID conflicts, the project is
    /// unavailable, or persistence fails.
    pub fn begin_routine_send(
        &self,
        input: BeginRoutineSendInput,
        operation: &ProjectOperationRef,
    ) -> Result<RoutineSendIntent, StoreError> {
        let BeginRoutineSendInput {
            operation_id,
            payload_version,
            payload_json,
            bindings,
        } = input;
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        let plan = validate_routine_send_begin(project, payload_version, &payload_json, &bindings)?;

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(super::TransactionBehavior::Immediate)?;
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let existing = load_routine_send(&transaction, project, operation_id)?;
            if let Some(existing) = existing {
                if existing.payload_version != payload_version
                    || existing.payload_hash != plan.payload_hash
                {
                    return Err(StoreError::CommandPayloadConflict);
                }
                transaction.commit()?;
                return Ok(existing);
            }
            let operation_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM routine_send_operations WHERE operation_id=?1",
                    [operation_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if operation_project.is_some() {
                return Err(StoreError::CommandPayloadConflict);
            }
            let record = insert_routine_send_intent(
                &transaction,
                project,
                operation_id,
                payload_version,
                &payload_json,
                &bindings,
                &plan,
            )?;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Loads one operation only through an authorized project operation reference.
    ///
    /// # Errors
    /// Returns an error if the operation permit is invalid or the persisted record is malformed.
    pub fn get_routine_send(
        &self,
        operation_id: CommandId,
        operation: &ProjectOperationRef,
    ) -> Result<Option<RoutineSendIntent>, StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            let record = load_routine_send(&transaction, project, operation_id)?;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Lists currently unresolved operations as a live project-scoped sweep, not a snapshot.
    /// New intents receive greater insertion sequences and may appear on later pages; operations
    /// reaching `GenerateAdmitted` disappear. Restart from no cursor after draining to discover
    /// later inserts. A missing record is not evidence that no provider dispatch occurred.
    ///
    /// # Errors
    /// Returns an error if the page size is invalid, the operation permit is invalid, or a stored
    /// record cannot be decoded.
    pub fn list_unresolved_routine_sends(
        &self,
        after: Option<RoutineSendCursor>,
        limit: usize,
        operation: &ProjectOperationRef,
    ) -> Result<RoutineSendPage, StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        if !(1..=MAX_ROUTINE_SEND_PAGE_SIZE).contains(&limit) {
            return Err(StoreError::InvalidRoutineSendPage);
        }
        let page_limit = i64::try_from(limit + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let after_sequence = after.map(|cursor| cursor.sequence);

        self.with_connection(|connection| {
            let mut statement = connection.prepare(&format!(
                "{ROUTINE_SEND_SELECT}
                 WHERE project_id=?1 AND stage IN ('intent_recorded','work_created','held')
                   AND (?2 IS NULL OR sequence>?2)
                 ORDER BY sequence LIMIT ?3"
            ))?;
            let rows = statement.query_map(
                params![project.to_string(), after_sequence, page_limit],
                RoutineSendDbRow::read,
            )?;
            let mut records = rows.collect::<Result<Vec<_>, _>>()?;
            let has_more = records.len() > limit;
            if has_more {
                records.truncate(limit);
            }
            let next_sequence = if has_more {
                records.last().map(|row| row.sequence)
            } else {
                None
            };
            let items = records
                .into_iter()
                .map(routine_send_record)
                .collect::<Result<Vec<_>, _>>()?;
            let next = next_sequence.map(|sequence| RoutineSendCursor { sequence });
            Ok(RoutineSendPage {
                items,
                has_more,
                next,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use tempfile::TempDir;

    fn intent(store: &Store, operation: &ProjectOperationRef, id: CommandId, text: &str) {
        store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id: id,
                    payload_version: 1,
                    payload_json: format!(r#"{{"request":"{text}"}}"#),
                    bindings: RoutineSendBindings {
                        held: Some(RoutineSendStageBinding {
                            command_id: id,
                            input_hash: "a".repeat(64),
                            held_message: Some(SeatMessageAdmissionInput {
                                delivery: HeldDeliveryId::from_uuid(id.as_uuid()),
                                expected_generation: None,
                                expected_control_revision: 0,
                                source: super::super::HeldDeliverySource {
                                    actor: super::super::Actor::User,
                                    command: id,
                                },
                                payload: super::super::ArtifactRef {
                                    path: super::super::ProjectRelativePath::new("message.json")
                                        .unwrap(),
                                    content_hash: super::super::ContentHash::sha256(b"message"),
                                    media_type: Some("application/json".to_owned()),
                                },
                            }),
                            held_seat: Some(SeatId::from_uuid(id.as_uuid())),
                        }),
                        ..RoutineSendBindings::default()
                    },
                },
                operation,
            )
            .unwrap();
    }

    fn recoverable_bindings(intent: &RoutineSendIntent) -> &RoutineSendBindings {
        match &intent.payload {
            RoutineSendPayload::Recoverable { bindings, .. } => bindings,
            RoutineSendPayload::Redacted => panic!("expected unresolved routine intent"),
        }
    }

    fn held_binding(
        command_id: CommandId,
        delivery: HeldDeliveryId,
        seat: SeatId,
        input_hash: &str,
    ) -> RoutineSendStageBinding {
        RoutineSendStageBinding {
            command_id,
            input_hash: input_hash.to_owned(),
            held_message: Some(SeatMessageAdmissionInput {
                delivery,
                expected_generation: None,
                expected_control_revision: 0,
                source: super::super::HeldDeliverySource {
                    actor: Actor::User,
                    command: command_id,
                },
                payload: super::super::ArtifactRef {
                    path: super::super::ProjectRelativePath::new("message.json").unwrap(),
                    content_hash: super::super::ContentHash::sha256(b"message"),
                    media_type: Some("application/json".to_owned()),
                },
            }),
            held_seat: Some(seat),
        }
    }

    struct HeldRetirementFixture {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        _permit: super::super::ProjectOperationPermit,
        operation_id: CommandId,
        binding: RoutineSendStageBinding,
        held_receipt: CommitReceipt,
        retirement: super::super::RetireHeldDeliveryInput,
    }

    fn record_held_stage(
        store: &Store,
        project: ProjectId,
        seat: SeatId,
        operation_id: CommandId,
        payload_hash: &str,
        binding: &RoutineSendStageBinding,
    ) -> CommitReceipt {
        let message = binding.held_message.as_ref().unwrap();
        let delivery = message.delivery;
        let held_receipt = CommitReceipt {
            command_id: binding.command_id,
            first_cursor: None,
            last_cursor: None,
            task: None,
            queue_item: None,
        };
        let record = HeldDeliveryRecord {
            id: delivery,
            project,
            seat,
            original_generation: message.expected_generation,
            source: message.source,
            payload: message.payload.clone(),
            reason: super::super::HeldDeliveryReason::ControlStateUnknown,
            created_at: Timestamp::now(),
            control_revision: message.expected_control_revision,
            revision: 1,
            disposition: HeldDeliveryDisposition::Held,
        };
        store
            .with_connection(|connection| {
                let transaction = connection
                    .transaction_with_behavior(super::super::TransactionBehavior::Immediate)?;
                transaction.execute(
                    "INSERT INTO held_deliveries(
                        id,project_id,seat_id,original_generation,source_command_id,created_at,
                        control_revision,revision,disposition,record_json
                     ) VALUES(?1,?2,?3,NULL,?4,?5,?6,1,'held',?7)",
                    params![
                        delivery.to_string(),
                        project.to_string(),
                        seat.to_string(),
                        binding.command_id.to_string(),
                        timestamp_text(record.created_at),
                        i64::try_from(record.control_revision).unwrap(),
                        serde_json::to_string(&record)?,
                    ],
                )?;
                advance_routine_send(
                    &transaction,
                    project,
                    RoutineSendStageGuard {
                        operation_id,
                        payload_hash,
                        command_id: binding.command_id,
                        input_hash: &binding.input_hash,
                        stage: RoutineSendStage::Held,
                        held_delivery: Some(delivery),
                    },
                    RoutineSendStage::Held,
                    &held_receipt,
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
        held_receipt
    }

    fn held_retirement_fixture() -> HeldRetirementFixture {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("routine-held-retirement.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "lead", "lead")
            .unwrap();
        let permit = store.begin_project_operation(project).unwrap();
        let operation = permit.as_ref();
        let operation_id = CommandId::new();
        let held_command = CommandId::new();
        let delivery = HeldDeliveryId::new();
        let binding = held_binding(held_command, delivery, seat, &"a".repeat(64));
        let begun = store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"active_task"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        held: Some(binding.clone()),
                        ..RoutineSendBindings::default()
                    },
                },
                &operation,
            )
            .unwrap();
        assert!(matches!(
            begun.payload,
            RoutineSendPayload::Recoverable { .. }
        ));
        let held_receipt = record_held_stage(
            &store,
            project,
            seat,
            operation_id,
            &begun.payload_hash,
            &binding,
        );
        HeldRetirementFixture {
            _directory: directory,
            store,
            project,
            _permit: permit,
            operation_id,
            binding,
            held_receipt,
            retirement: super::super::RetireHeldDeliveryInput {
                command_id: CommandId::new(),
                project,
                seat,
                delivery,
                expected_revision: 1,
                actor: Actor::User,
                reason: super::super::HeldDeliveryRetirementReason::UserDiscarded,
            },
        }
    }

    fn assert_retirement_terminal_state(
        store: &Store,
        project: ProjectId,
        operation_id: CommandId,
        operation: &super::super::ProjectOperationRef,
        held_receipt: &CommitReceipt,
        retirement_receipt: &CommitReceipt,
    ) {
        let terminal = store
            .get_routine_send(operation_id, operation)
            .unwrap()
            .unwrap();
        assert_eq!(terminal.stage, RoutineSendStage::Retired);
        assert_eq!(terminal.held_receipt.as_ref(), Some(held_receipt));
        assert_eq!(
            terminal.retirement_receipt.as_ref(),
            Some(retirement_receipt)
        );
        assert!(terminal.generate_receipt.is_none());
        assert_eq!(terminal.payload, RoutineSendPayload::Redacted);
        store
            .with_connection(|connection| {
                let (payload_json, bindings_json): (Option<String>, String) = connection
                    .query_row(
                        "SELECT payload_json,bindings_json FROM routine_send_operations
                         WHERE project_id=?1 AND operation_id=?2",
                        params![project.to_string(), operation_id.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )?;
                let bindings: RoutineSendBindings = serde_json::from_str(&bindings_json)?;
                assert!(payload_json.is_none());
                assert!(bindings.held.unwrap().held_message.is_none());
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .list_unresolved_routine_sends(None, 10, operation)
                .unwrap()
                .items
                .len(),
            0
        );
    }

    fn assert_retirement_event_replay(
        store: &Store,
        project: ProjectId,
        retirement: super::super::RetireHeldDeliveryInput,
        receipt: &CommitReceipt,
    ) {
        let before = store
            .events_after(project, super::super::EventCursor::ZERO, 100)
            .unwrap();
        assert_eq!(&store.retire_held_delivery(retirement).unwrap(), receipt);
        assert_eq!(
            store
                .events_after(project, super::super::EventCursor::ZERO, 100)
                .unwrap(),
            before
        );
    }

    fn assert_retired_intent_replay(
        store: &Store,
        operation: &super::super::ProjectOperationRef,
        operation_id: CommandId,
        binding: RoutineSendStageBinding,
    ) {
        let replay = store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"active_task"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        held: Some(binding.clone()),
                        ..RoutineSendBindings::default()
                    },
                },
                operation,
            )
            .unwrap();
        assert_eq!(replay.stage, RoutineSendStage::Retired);
        assert_eq!(replay.payload, RoutineSendPayload::Redacted);

        let mut colliding_binding = binding.clone();
        colliding_binding.held_message.as_mut().unwrap().delivery = HeldDeliveryId::new();
        assert!(matches!(
            store.begin_routine_send(
                BeginRoutineSendInput {
                    operation_id: CommandId::new(),
                    payload_version: 1,
                    payload_json: r#"{"route":"active_task","ask":"different operation"}"#
                        .to_owned(),
                    bindings: RoutineSendBindings {
                        held: Some(colliding_binding),
                        ..RoutineSendBindings::default()
                    },
                },
                operation,
            ),
            Err(StoreError::CommandPayloadConflict)
        ));
        assert!(matches!(
            store.begin_routine_send(
                BeginRoutineSendInput {
                    operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"active_task","ask":"changed"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        held: Some(binding),
                        ..RoutineSendBindings::default()
                    },
                },
                operation,
            ),
            Err(StoreError::CommandPayloadConflict)
        ));
    }

    #[test]
    fn routine_held_retirement_is_terminal_and_replay_safe() {
        let fixture = held_retirement_fixture();
        let HeldRetirementFixture {
            store,
            project,
            _permit: permit,
            operation_id,
            binding,
            held_receipt,
            retirement: retire,
            ..
        } = fixture;
        let operation = permit.as_ref();
        let receipt = store.retire_held_delivery(retire).unwrap();
        assert_retirement_terminal_state(
            &store,
            project,
            operation_id,
            &operation,
            &held_receipt,
            &receipt,
        );

        assert_retirement_event_replay(&store, project, retire, &receipt);
        assert_retired_intent_replay(&store, &operation, operation_id, binding);
    }

    struct ActiveTaskRoutineFixture {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        seat: SeatId,
        task: super::super::TaskId,
        permit: super::super::ProjectOperationPermit,
        operation_id: CommandId,
        command_id: CommandId,
        delivery: HeldDeliveryId,
        run: super::super::RunId,
        attempt: super::super::AttemptId,
        scope: super::super::Scope,
        message: SeatMessageAdmissionInput,
        payload_hash: super::super::GeneratePayloadHashV1,
        intent_hash: String,
    }

    fn active_task_routine_fixture() -> ActiveTaskRoutineFixture {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("routine-held-admission.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = super::super::TaskId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "lead", "lead")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "held user request",
                super::super::QueueItemId::new(),
                seat,
            )
            .unwrap();
        let permit = store.begin_project_operation(project).unwrap();
        let operation = permit.as_ref();
        let command_id = CommandId::new();
        let delivery = HeldDeliveryId::new();
        let run = super::super::RunId::new();
        let attempt = super::super::AttemptId::new();
        let scope = super::super::Scope::new(project, None, None).unwrap();
        let message = SeatMessageAdmissionInput {
            delivery,
            expected_generation: None,
            expected_control_revision: 0,
            source: super::super::HeldDeliverySource {
                actor: Actor::User,
                command: command_id,
            },
            payload: super::super::ArtifactRef {
                path: super::super::ProjectRelativePath::new("messages/held.json").unwrap(),
                content_hash: super::super::ContentHash::sha256(b"held user message"),
                media_type: Some("application/json".to_owned()),
            },
        };
        let payload_hash = super::super::GeneratePayloadHashV1(super::super::ContentHash::sha256(
            b"frozen Generate request",
        ));
        let binding = Store::routine_seat_message_stage_binding(
            command_id,
            &payload_hash,
            run,
            attempt,
            task,
            &scope,
            &[],
            seat,
            "routine-held-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &message,
        )
        .unwrap();
        let operation_id = CommandId::new();
        let begun = store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"active_task","message":"question"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        held: Some(binding),
                        ..RoutineSendBindings::default()
                    },
                },
                &operation,
            )
            .unwrap();
        ActiveTaskRoutineFixture {
            _directory: directory,
            store,
            project,
            seat,
            task,
            permit,
            operation_id,
            command_id,
            delivery,
            run,
            attempt,
            scope,
            message,
            payload_hash,
            intent_hash: begun.payload_hash,
        }
    }

    fn reject_unrelated_held_delivery_id(fixture: &ActiveTaskRoutineFixture) {
        let operation = fixture.permit.as_ref();
        let collision_command = CommandId::new();
        let collision_message = SeatMessageAdmissionInput {
            delivery: fixture.delivery,
            expected_generation: None,
            expected_control_revision: 0,
            source: super::super::HeldDeliverySource {
                actor: Actor::User,
                command: collision_command,
            },
            payload: super::super::ArtifactRef {
                path: super::super::ProjectRelativePath::new("messages/unrelated.json").unwrap(),
                content_hash: super::super::ContentHash::sha256(b"unrelated message"),
                media_type: Some("application/json".to_owned()),
            },
        };
        assert!(matches!(
            fixture.store.admit_seat_message(
                collision_command,
                &fixture.payload_hash,
                super::super::RunId::new(),
                super::super::AttemptId::new(),
                fixture.task,
                &fixture.scope,
                Vec::new(),
                fixture.seat,
                "unrelated-message",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
                &collision_message,
                &operation,
            ),
            Err(StoreError::HeldDeliveryConflict)
        ));
        let collision_was_recorded = fixture
            .store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1)",
                    [fixture.delivery.to_string()],
                    |row| row.get::<_, bool>(0),
                )?)
            })
            .unwrap();
        assert!(!collision_was_recorded);
        assert_eq!(
            fixture
                .store
                .get_routine_send(fixture.operation_id, &operation)
                .unwrap()
                .unwrap()
                .stage,
            RoutineSendStage::IntentRecorded
        );
    }

    fn admit_and_retire_routine_held_message(fixture: &ActiveTaskRoutineFixture) {
        let operation = fixture.permit.as_ref();
        let held = fixture
            .store
            .admit_seat_message_for_routine(
                fixture.operation_id,
                &fixture.intent_hash,
                fixture.command_id,
                &fixture.payload_hash,
                fixture.run,
                fixture.attempt,
                fixture.task,
                &fixture.scope,
                Vec::new(),
                fixture.seat,
                "routine-held-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
                &fixture.message,
                &operation,
            )
            .unwrap();
        let super::super::SeatMessageAdmission::Held { record, receipt } = held else {
            panic!("missing delivery policy should hold the message");
        };
        assert_eq!(receipt.command_id, fixture.command_id);
        let retirement = super::super::RetireHeldDeliveryInput {
            command_id: CommandId::new(),
            project: fixture.project,
            seat: fixture.seat,
            delivery: fixture.delivery,
            expected_revision: record.revision,
            actor: Actor::User,
            reason: super::super::HeldDeliveryRetirementReason::UserDiscarded,
        };
        let retired_receipt = fixture.store.retire_held_delivery(retirement).unwrap();
        let state = fixture
            .store
            .get_routine_send(fixture.operation_id, &operation)
            .unwrap()
            .unwrap();
        assert_eq!(state.stage, RoutineSendStage::Retired);
        assert_eq!(state.held_receipt, Some(receipt));
        assert_eq!(state.retirement_receipt, Some(retired_receipt.clone()));
        assert!(state.generate_receipt.is_none());
        assert_eq!(
            fixture
                .store
                .list_unresolved_routine_sends(None, 10, &operation)
                .unwrap()
                .items
                .len(),
            0
        );
        assert_eq!(
            fixture.store.retire_held_delivery(retirement).unwrap(),
            retired_receipt
        );
        assert_eq!(
            fixture
                .store
                .get_routine_send(fixture.operation_id, &operation)
                .unwrap()
                .unwrap()
                .stage,
            RoutineSendStage::Retired
        );
    }

    #[test]
    fn routine_active_task_hold_retirement_uses_atomic_store_receipts() {
        let fixture = active_task_routine_fixture();
        reject_unrelated_held_delivery_id(&fixture);
        admit_and_retire_routine_held_message(&fixture);
    }

    struct RoutineTaskProjectFixture {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        seat: SeatId,
        task: super::super::TaskId,
        permit: Option<super::super::ProjectOperationPermit>,
        scope: super::super::Scope,
    }

    fn routine_task_project_fixture(file_name: &str) -> RoutineTaskProjectFixture {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join(file_name)).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = super::super::TaskId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "lead", "lead")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "held user request",
                super::super::QueueItemId::new(),
                seat,
            )
            .unwrap();
        let permit = store.begin_project_operation(project).unwrap();
        let scope = super::super::Scope::new(project, None, None).unwrap();
        RoutineTaskProjectFixture {
            _directory: directory,
            store,
            project,
            seat,
            task,
            permit: Some(permit),
            scope,
        }
    }

    struct HeldReleaseRoutineFixture {
        project: RoutineTaskProjectFixture,
        delivery: HeldDeliveryId,
        message: SeatMessageAdmissionInput,
        external_payload_hash: super::super::GeneratePayloadHashV1,
        operation_id: CommandId,
        held_revision: u64,
        held_receipt: CommitReceipt,
    }

    fn held_release_routine_fixture() -> HeldReleaseRoutineFixture {
        let project = routine_task_project_fixture("routine-held-release.sqlite3");
        let operation = project.permit.as_ref().expect("fixture permit").as_ref();
        let run = super::super::RunId::new();
        let attempt = super::super::AttemptId::new();
        let held_command = CommandId::new();
        let delivery = HeldDeliveryId::new();
        let message = SeatMessageAdmissionInput {
            delivery,
            expected_generation: None,
            expected_control_revision: 0,
            source: super::super::HeldDeliverySource {
                actor: Actor::User,
                command: held_command,
            },
            payload: super::super::ArtifactRef {
                path: super::super::ProjectRelativePath::new("messages/routine.json").unwrap(),
                content_hash: super::super::ContentHash::sha256(b"routine request"),
                media_type: Some("application/json".to_owned()),
            },
        };
        let external_payload_hash = super::super::GeneratePayloadHashV1(
            super::super::ContentHash::sha256(b"frozen routine Generate request"),
        );
        let binding = Store::routine_seat_message_stage_binding(
            held_command,
            &external_payload_hash,
            run,
            attempt,
            project.task,
            &project.scope,
            &[],
            project.seat,
            "routine-held-release",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &message,
        )
        .unwrap();
        let operation_id = CommandId::new();
        let begun = project
            .store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"active_task","message":"request"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        held: Some(binding),
                        ..RoutineSendBindings::default()
                    },
                },
                &operation,
            )
            .unwrap();
        let held_result = project
            .store
            .admit_seat_message_for_routine(
                operation_id,
                &begun.payload_hash,
                held_command,
                &external_payload_hash,
                run,
                attempt,
                project.task,
                &project.scope,
                Vec::new(),
                project.seat,
                "routine-held-release",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
                &message,
                &operation,
            )
            .unwrap();
        let super::super::SeatMessageAdmission::Held {
            record,
            receipt: held_receipt,
        } = held_result
        else {
            panic!("missing delivery policy should hold the message");
        };
        HeldReleaseRoutineFixture {
            project,
            delivery,
            message,
            external_payload_hash,
            operation_id,
            held_revision: record.revision,
            held_receipt,
        }
    }

    fn switch_routine_fixture_to_automatic(fixture: &mut RoutineTaskProjectFixture) {
        fixture
            .permit
            .take()
            .expect("fixture permit")
            .complete_without_generation(&fixture.store)
            .unwrap();
        fixture
            .store
            .set_seat_delivery_policy(
                CommandId::new(),
                fixture.project,
                fixture.seat,
                None,
                0,
                super::super::DeliveryPolicy::Automatic,
            )
            .unwrap();
        fixture.permit = Some(
            fixture
                .store
                .begin_project_operation(fixture.project)
                .unwrap(),
        );
    }

    fn release_routine_held_delivery(fixture: &mut HeldReleaseRoutineFixture) {
        switch_routine_fixture_to_automatic(&mut fixture.project);
        let operation = fixture
            .project
            .permit
            .as_ref()
            .expect("fixture permit")
            .as_ref();
        let generate_command = CommandId::new();
        let generate_run = super::super::RunId::new();
        let generate_attempt = super::super::AttemptId::new();
        let held_admission = super::super::HeldGenerateAdmission {
            project: fixture.project.project,
            seat: fixture.project.seat,
            delivery: fixture.delivery,
            expected_delivery_revision: fixture.held_revision,
            expected_generation: None,
            expected_control_revision: 1,
            payload: fixture.message.payload.clone(),
            actor: Actor::User,
        };
        let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1));
        let admitted = fixture
            .project
            .store
            .admit_held_generate(
                generate_command,
                &fixture.external_payload_hash,
                generate_run,
                generate_attempt,
                fixture.project.task,
                &fixture.project.scope,
                Vec::new(),
                fixture.project.seat,
                "routine-held-release",
                expires_at,
                &held_admission,
                &operation,
            )
            .unwrap();
        let intent = fixture
            .project
            .store
            .get_routine_send(fixture.operation_id, &operation)
            .unwrap()
            .unwrap();
        assert_eq!(intent.stage, RoutineSendStage::GenerateAdmitted);
        assert_eq!(intent.payload, RoutineSendPayload::Redacted);
        assert_eq!(intent.held_receipt, Some(fixture.held_receipt.clone()));
        assert_eq!(intent.generate_receipt, Some(admitted.receipt.clone()));
        assert_eq!(
            fixture
                .project
                .store
                .list_unresolved_routine_sends(None, 10, &operation)
                .unwrap()
                .items,
            Vec::new()
        );

        let replay = fixture
            .project
            .store
            .admit_held_generate(
                generate_command,
                &fixture.external_payload_hash,
                generate_run,
                generate_attempt,
                fixture.project.task,
                &fixture.project.scope,
                Vec::new(),
                fixture.project.seat,
                "renewed-routine-held-release-lease",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
                &held_admission,
                &operation,
            )
            .unwrap();
        assert!(!replay.newly_admitted);
        assert_eq!(replay.receipt, admitted.receipt);
        assert_eq!(
            fixture
                .project
                .store
                .get_routine_send(fixture.operation_id, &operation)
                .unwrap()
                .unwrap()
                .stage,
            RoutineSendStage::GenerateAdmitted,
            "replay with a renewed lease must preserve the original admission"
        );
    }

    #[test]
    fn routine_held_release_records_generate_receipt_atomically_and_replays() {
        let mut fixture = held_release_routine_fixture();
        release_routine_held_delivery(&mut fixture);
    }

    struct NewWorkRoutineFixture {
        _directory: TempDir,
        store: Store,
        seat: SeatId,
        permit: super::super::ProjectOperationPermit,
        scope: super::super::Scope,
        task: super::super::TaskId,
        create_work: super::super::CreateWorkInput,
        create_binding: RoutineSendStageBinding,
        external_payload_hash: super::super::GeneratePayloadHashV1,
        run: super::super::RunId,
        attempt: super::super::AttemptId,
        generate_command: CommandId,
        expires_at: Timestamp,
        generate_binding: RoutineSendStageBinding,
        operation_id: CommandId,
        intent_hash: String,
    }

    fn new_work_routine_fixture() -> NewWorkRoutineFixture {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("routine-new-work.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "lead", "lead")
            .unwrap();
        let permit = store.begin_project_operation(project).unwrap();
        let operation = permit.as_ref();
        let scope = super::super::Scope::new(project, None, None).unwrap();
        let task = super::super::TaskId::new();
        let create_work = super::super::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope,
            title: "Follow up on the request".to_owned(),
            outcome: "Resolve the user's request".to_owned(),
            done_condition: "The lead has responded".to_owned(),
            first_obligation: super::super::QueueItemId::new(),
            owner: seat,
            source_revision: None,
        };
        let create_binding = Store::routine_create_work_stage_binding(&create_work).unwrap();
        let external_payload_hash = super::super::GeneratePayloadHashV1(
            super::super::ContentHash::sha256(b"frozen new-work Generate request"),
        );
        let run = super::super::RunId::new();
        let attempt = super::super::AttemptId::new();
        let generate_command = CommandId::new();
        let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1));
        let generate_binding = Store::routine_generate_stage_binding(
            generate_command,
            &external_payload_hash,
            run,
            attempt,
            task,
            &scope,
            &[],
            seat,
            "routine-new-work",
            expires_at,
        )
        .unwrap();
        let operation_id = CommandId::new();
        let begun = store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"new_work","request":"follow up"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        create_work: Some(create_binding.clone()),
                        held: None,
                        generate: Some(generate_binding.clone()),
                    },
                },
                &operation,
            )
            .unwrap();

        NewWorkRoutineFixture {
            _directory: directory,
            store,
            seat,
            permit,
            scope,
            task,
            create_work,
            create_binding,
            external_payload_hash,
            run,
            attempt,
            generate_command,
            expires_at,
            generate_binding,
            operation_id,
            intent_hash: begun.payload_hash,
        }
    }

    fn create_routine_work(fixture: &NewWorkRoutineFixture) -> CommitReceipt {
        let operation = fixture.permit.as_ref();
        let unrelated_work = super::super::CreateWorkInput {
            command_id: fixture.create_work.command_id,
            task: super::super::TaskId::new(),
            scope: fixture.scope,
            title: "Unrelated work".to_owned(),
            outcome: "Unrelated outcome".to_owned(),
            done_condition: "Unrelated completion".to_owned(),
            first_obligation: super::super::QueueItemId::new(),
            owner: fixture.seat,
            source_revision: None,
        };
        assert!(matches!(
            fixture.store.create_work(unrelated_work),
            Err(super::super::StoreError::CommandPayloadConflict)
        ));

        let created = fixture
            .store
            .create_work_for_routine(
                fixture.operation_id,
                &fixture.intent_hash,
                fixture.create_work.clone(),
                &operation,
            )
            .unwrap();
        assert_eq!(created.task, Some(fixture.task));
        assert_eq!(
            fixture
                .store
                .get_routine_send(fixture.operation_id, &operation)
                .unwrap()
                .unwrap()
                .stage,
            RoutineSendStage::WorkCreated
        );
        assert_eq!(
            fixture
                .store
                .create_work_for_routine(
                    fixture.operation_id,
                    &fixture.intent_hash,
                    fixture.create_work.clone(),
                    &operation
                )
                .unwrap(),
            created,
            "exact CreateWork retry must return its original receipt"
        );
        created
    }

    fn admit_routine_generate(fixture: &NewWorkRoutineFixture, created: &CommitReceipt) {
        let operation = fixture.permit.as_ref();
        let admitted = fixture
            .store
            .admit_generate_for_routine(
                fixture.operation_id,
                &fixture.intent_hash,
                fixture.generate_command,
                &fixture.external_payload_hash,
                fixture.run,
                fixture.attempt,
                fixture.task,
                &fixture.scope,
                Vec::new(),
                fixture.seat,
                "routine-new-work",
                fixture.expires_at,
                &operation,
            )
            .unwrap();
        let terminal = fixture
            .store
            .get_routine_send(fixture.operation_id, &operation)
            .unwrap()
            .unwrap();
        assert_eq!(terminal.stage, RoutineSendStage::GenerateAdmitted);
        assert_eq!(terminal.payload, RoutineSendPayload::Redacted);
        assert_eq!(terminal.work_receipt, Some((*created).clone()));
        assert_eq!(terminal.generate_receipt, Some(admitted.receipt.clone()));
        assert_eq!(
            fixture
                .store
                .list_unresolved_routine_sends(None, 10, &operation)
                .unwrap()
                .items,
            Vec::new()
        );

        let replay = fixture
            .store
            .admit_generate_for_routine(
                fixture.operation_id,
                &fixture.intent_hash,
                fixture.generate_command,
                &fixture.external_payload_hash,
                fixture.run,
                fixture.attempt,
                fixture.task,
                &fixture.scope,
                Vec::new(),
                fixture.seat,
                "renewed-routine-new-work",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
                &operation,
            )
            .unwrap();
        assert!(!replay.newly_admitted);
        assert_eq!(replay.receipt, admitted.receipt);
        let begin_replay = fixture
            .store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id: fixture.operation_id,
                    payload_version: 1,
                    payload_json: r#"{"route":"new_work","request":"follow up"}"#.to_owned(),
                    bindings: RoutineSendBindings {
                        create_work: Some(fixture.create_binding.clone()),
                        held: None,
                        generate: Some(fixture.generate_binding.clone()),
                    },
                },
                &operation,
            )
            .unwrap();
        assert_eq!(begin_replay.stage, RoutineSendStage::GenerateAdmitted);
        assert_eq!(begin_replay.payload, RoutineSendPayload::Redacted);
        assert_eq!(
            fixture
                .store
                .get_routine_send(fixture.operation_id, &operation)
                .unwrap()
                .unwrap()
                .stage,
            RoutineSendStage::GenerateAdmitted,
            "exact Generate replay must not regress the terminal stage"
        );
    }

    #[test]
    fn routine_new_work_stages_commit_and_replay_without_regression() {
        let fixture = new_work_routine_fixture();
        let created = create_routine_work(&fixture);
        admit_routine_generate(&fixture, &created);
    }

    struct RoutinePagesFixture {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        foreign_project: ProjectId,
        permit: super::super::ProjectOperationPermit,
        first: CommandId,
        second: CommandId,
        later: CommandId,
    }

    fn routine_pages_fixture() -> RoutinePagesFixture {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("routine-send.sqlite3")).unwrap();
        let project = ProjectId::new();
        let foreign_project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        store
            .create_project(CommandId::new(), foreign_project, "other project")
            .unwrap();
        let permit = store.begin_project_operation(project).unwrap();
        RoutinePagesFixture {
            _directory: directory,
            store,
            project,
            foreign_project,
            permit,
            first: CommandId::new(),
            second: CommandId::new(),
            later: CommandId::new(),
        }
    }

    fn assert_routine_replay_conflicts(fixture: &RoutinePagesFixture) {
        let operation = fixture.permit.as_ref();
        intent(&fixture.store, &operation, fixture.first, "first");
        intent(&fixture.store, &operation, fixture.first, "first");
        let duplicate_delivery = fixture.store.begin_routine_send(
            BeginRoutineSendInput {
                operation_id: CommandId::new(),
                payload_version: 1,
                payload_json: r#"{"request":"duplicate delivery"}"#.to_owned(),
                bindings: RoutineSendBindings {
                    held: Some(held_binding(
                        CommandId::new(),
                        HeldDeliveryId::from_uuid(fixture.first.as_uuid()),
                        SeatId::from_uuid(fixture.first.as_uuid()),
                        &"b".repeat(64),
                    )),
                    ..RoutineSendBindings::default()
                },
            },
            &operation,
        );
        assert!(matches!(
            duplicate_delivery,
            Err(StoreError::HeldDeliveryConflict)
        ));
        let existing = fixture
            .store
            .get_routine_send(fixture.first, &operation)
            .unwrap()
            .unwrap();
        let changed_payload = BeginRoutineSendInput {
            operation_id: fixture.first,
            payload_version: 1,
            payload_json: r#"{"request":"changed"}"#.to_owned(),
            bindings: recoverable_bindings(&existing).clone(),
        };
        assert!(matches!(
            fixture
                .store
                .begin_routine_send(changed_payload, &operation),
            Err(StoreError::CommandPayloadConflict)
        ));
        let changed_manifest = BeginRoutineSendInput {
            operation_id: fixture.first,
            payload_version: 1,
            payload_json: r#"{"request":"first"}"#.to_owned(),
            bindings: RoutineSendBindings {
                held: Some(held_binding(
                    fixture.first,
                    HeldDeliveryId::from_uuid(fixture.first.as_uuid()),
                    SeatId::from_uuid(fixture.first.as_uuid()),
                    &"b".repeat(64),
                )),
                ..RoutineSendBindings::default()
            },
        };
        assert!(matches!(
            fixture
                .store
                .begin_routine_send(changed_manifest, &operation),
            Err(StoreError::CommandPayloadConflict)
        ));
    }

    fn terminalize_routine_intent_for_page_test(
        store: &Store,
        project: ProjectId,
        operation: &super::super::ProjectOperationRef,
        operation_id: CommandId,
    ) {
        let intent = store
            .get_routine_send(operation_id, operation)
            .unwrap()
            .unwrap();
        let binding = recoverable_bindings(&intent).held.as_ref().unwrap();
        let receipt = CommitReceipt {
            command_id: operation_id,
            first_cursor: None,
            last_cursor: None,
            task: None,
            queue_item: None,
        };
        store
            .with_connection(|connection| {
                let transaction = connection
                    .transaction_with_behavior(super::super::TransactionBehavior::Immediate)?;
                advance_routine_send(
                    &transaction,
                    project,
                    RoutineSendStageGuard {
                        operation_id,
                        payload_hash: &intent.payload_hash,
                        command_id: operation_id,
                        input_hash: &binding.input_hash,
                        stage: RoutineSendStage::Held,
                        held_delivery: binding
                            .held_message
                            .as_ref()
                            .map(|message| message.delivery),
                    },
                    RoutineSendStage::GenerateAdmitted,
                    &receipt,
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
    }

    fn assert_foreign_routine_page_access_is_scoped(fixture: &RoutinePagesFixture) {
        let foreign_permit = fixture
            .store
            .begin_project_operation(fixture.foreign_project)
            .unwrap();
        let foreign_operation = foreign_permit.as_ref();
        assert_eq!(
            fixture
                .store
                .list_unresolved_routine_sends(None, 10, &foreign_operation)
                .unwrap()
                .items
                .len(),
            0
        );
        assert!(
            fixture
                .store
                .get_routine_send(fixture.first, &foreign_operation)
                .unwrap()
                .is_none()
        );
        drop(foreign_permit);
        assert!(matches!(
            fixture
                .store
                .get_routine_send(fixture.first, &foreign_operation),
            Err(StoreError::InvalidOperationPermit)
        ));
    }

    #[test]
    fn routine_intent_replay_and_live_pages_are_project_scoped() {
        let fixture = routine_pages_fixture();
        let operation = fixture.permit.as_ref();
        intent(&fixture.store, &operation, fixture.first, "first");
        intent(&fixture.store, &operation, fixture.second, "second");
        assert_routine_replay_conflicts(&fixture);
        let first_page = fixture
            .store
            .list_unresolved_routine_sends(None, 1, &operation)
            .unwrap();
        assert!(first_page.has_more);
        assert_eq!(first_page.items[0].operation_id, fixture.first);
        let cursor = first_page.next.expect("first page has continuation");
        intent(&fixture.store, &operation, fixture.later, "later");
        terminalize_routine_intent_for_page_test(
            &fixture.store,
            fixture.project,
            &operation,
            fixture.second,
        );
        intent(&fixture.store, &operation, fixture.second, "second");
        let next_page = fixture
            .store
            .list_unresolved_routine_sends(Some(cursor), 2, &operation)
            .unwrap();
        assert!(!next_page.has_more);
        assert_eq!(
            next_page
                .items
                .iter()
                .map(|item| item.operation_id)
                .collect::<Vec<_>>(),
            vec![fixture.later]
        );
        assert_foreign_routine_page_access_is_scoped(&fixture);
    }

    #[test]
    fn concurrent_exact_routine_intent_retries_return_one_frozen_record() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("routine-send.sqlite3")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        let operation_id = CommandId::new();
        let child_command_id = CommandId::new();
        let input = BeginRoutineSendInput {
            operation_id,
            payload_version: 1,
            payload_json: r#"{"request":"same frozen request"}"#.to_owned(),
            bindings: RoutineSendBindings {
                held: Some(RoutineSendStageBinding {
                    command_id: child_command_id,
                    input_hash: "c".repeat(64),
                    held_message: Some(SeatMessageAdmissionInput {
                        delivery: HeldDeliveryId::new(),
                        expected_generation: None,
                        expected_control_revision: 0,
                        source: super::super::HeldDeliverySource {
                            actor: super::super::Actor::User,
                            command: child_command_id,
                        },
                        payload: super::super::ArtifactRef {
                            path: super::super::ProjectRelativePath::new("message.json").unwrap(),
                            content_hash: super::super::ContentHash::sha256(b"message"),
                            media_type: Some("application/json".to_owned()),
                        },
                    }),
                    held_seat: Some(SeatId::from_uuid(child_command_id.as_uuid())),
                }),
                ..RoutineSendBindings::default()
            },
        };
        let barrier = Arc::new(Barrier::new(2));
        let results = [0, 1].map(|_| {
            let store = store.clone();
            let barrier = Arc::clone(&barrier);
            let input = input.clone();
            std::thread::spawn(move || {
                let permit = store.begin_project_operation(project).unwrap();
                barrier.wait();
                store.begin_routine_send(input, &permit.as_ref()).unwrap()
            })
        });
        let [left_handle, right_handle] = results;
        let left = left_handle.join().unwrap();
        let right = right_handle.join().unwrap();
        assert_eq!(left, right);
    }
}
