use super::{
    CommandId, CommitReceipt, ProjectId, ProjectOperationRef, Store, StoreError, Timestamp,
    parse_timestamp, payload_hash, timestamp_text,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

/// Maximum serialized immutable routine-send payload accepted by the Store.
pub const MAX_ROUTINE_SEND_PAYLOAD_BYTES: usize = 1_048_576;
/// Maximum number of unresolved routine-send records returned in one page.
pub const MAX_ROUTINE_SEND_PAGE_SIZE: usize = 50;

/// Versioned immutable route and request snapshot supplied by Runtime.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BeginRoutineSendInput {
    /// Stable parent operation ID reused across retries and process restarts.
    pub operation_id: CommandId,
    /// Serialization schema for `payload_json`.
    pub payload_version: u32,
    /// Deterministically serialized Runtime payload, including every stable child ID.
    pub payload_json: String,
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
}

impl RoutineSendStage {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::IntentRecorded => "intent_recorded",
            Self::WorkCreated => "work_created",
            Self::Held => "held",
            Self::GenerateAdmitted => "generate_admitted",
        }
    }

    fn parse(value: &str) -> Result<Self, StoreError> {
        match value {
            "intent_recorded" => Ok(Self::IntentRecorded),
            "work_created" => Ok(Self::WorkCreated),
            "held" => Ok(Self::Held),
            "generate_admitted" => Ok(Self::GenerateAdmitted),
            _ => Err(StoreError::MalformedRecord),
        }
    }

    const fn unresolved(self) -> bool {
        !matches!(self, Self::GenerateAdmitted)
    }
}

/// Immutable intent identity supplied to a stage-producing Store transaction.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoutineSendStageGuard<'a> {
    pub operation_id: CommandId,
    pub payload_hash: &'a str,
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
    let existing: Option<(String, String)> = transaction
        .query_row(
            "SELECT payload_hash,stage FROM routine_send_operations
             WHERE operation_id=?1 AND project_id=?2",
            params![guard.operation_id.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((payload_hash, stage)) = existing else {
        return Err(StoreError::RoutineSendIntentNotFound);
    };
    if payload_hash != guard.payload_hash {
        return Err(StoreError::CommandPayloadConflict);
    }
    let allowed = match (stage.as_str(), next_stage) {
        ("intent_recorded", RoutineSendStage::WorkCreated)
        | ("intent_recorded", RoutineSendStage::Held)
        | ("intent_recorded", RoutineSendStage::GenerateAdmitted)
        | ("work_created", RoutineSendStage::Held)
        | ("work_created", RoutineSendStage::GenerateAdmitted)
        | ("held", RoutineSendStage::GenerateAdmitted) => true,
        _ => false,
    };
    if !allowed {
        return Err(StoreError::InvalidRoutineSendIntent);
    }
    let receipt_json = serde_json::to_string(receipt)?;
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
            let sql = format!(
                "UPDATE routine_send_operations SET stage=?1,{receipt_column}=?2,
                    updated_at=?3 WHERE operation_id=?4 AND project_id=?5 AND payload_hash=?6"
            );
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
        RoutineSendStage::IntentRecorded => return Err(StoreError::InvalidRoutineSendIntent),
    }
    Ok(())
}

pub(crate) fn validate_routine_send_stage(
    transaction: &Transaction<'_>,
    project: ProjectId,
    guard: RoutineSendStageGuard<'_>,
    allowed_stages: &[RoutineSendStage],
) -> Result<RoutineSendStage, StoreError> {
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT payload_hash,stage FROM routine_send_operations
             WHERE operation_id=?1 AND project_id=?2",
            params![guard.operation_id.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((stored_hash, stage)) = row else {
        return Err(StoreError::RoutineSendIntentNotFound);
    };
    if stored_hash != guard.payload_hash {
        return Err(StoreError::CommandPayloadConflict);
    }
    let stage = RoutineSendStage::parse(&stage)?;
    if !allowed_stages.contains(&stage) {
        return Err(StoreError::InvalidRoutineSendIntent);
    }
    Ok(stage)
}

/// Authorized view of one immutable routine-send operation and its authoritative Store receipts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoutineSendIntent {
    pub operation_id: CommandId,
    pub project: ProjectId,
    pub payload_version: u32,
    pub payload_json: String,
    pub payload_hash: String,
    pub stage: RoutineSendStage,
    /// Present after CreateWork commits; never means the lead received the request.
    pub work_receipt: Option<CommitReceipt>,
    /// Present after a Held delivery is recorded; it does not prove provider dispatch.
    pub held_receipt: Option<CommitReceipt>,
    /// Present after Generate admission commits; it does not prove provider delivery.
    pub generate_receipt: Option<CommitReceipt>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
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

fn routine_send_record(
    operation_id: &str,
    project: &str,
    payload_version: i64,
    payload_json: &str,
    payload_hash: &str,
    stage: &str,
    work_receipt_json: Option<&str>,
    held_receipt_json: Option<&str>,
    generate_receipt_json: Option<&str>,
    created_at: &str,
    updated_at: &str,
) -> Result<RoutineSendIntent, StoreError> {
    Ok(RoutineSendIntent {
        operation_id: super::parse_id(operation_id)?,
        project: super::parse_id(project)?,
        payload_version: u32::try_from(payload_version)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        payload_json: payload_json.to_owned(),
        payload_hash: payload_hash.to_owned(),
        stage: RoutineSendStage::parse(stage)?,
        work_receipt: work_receipt_json.map(serde_json::from_str).transpose()?,
        held_receipt: held_receipt_json.map(serde_json::from_str).transpose()?,
        generate_receipt: generate_receipt_json
            .map(serde_json::from_str)
            .transpose()?,
        created_at: parse_timestamp(created_at)?,
        updated_at: parse_timestamp(updated_at)?,
    })
}

const ROUTINE_SEND_SELECT: &str = "SELECT operation_id,project_id,payload_version,payload_json,
    payload_hash,stage,work_receipt_json,held_receipt_json,generate_receipt_json,
    created_at,updated_at,sequence
    FROM routine_send_operations";

fn load_routine_send(
    transaction: &Transaction<'_>,
    project: ProjectId,
    operation_id: CommandId,
) -> Result<Option<RoutineSendIntent>, StoreError> {
    let raw: Option<(
        String,
        String,
        i64,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        i64,
    )> = transaction
        .query_row(
            &format!("{ROUTINE_SEND_SELECT} WHERE project_id=?1 AND operation_id=?2"),
            params![project.to_string(), operation_id.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            },
        )
        .optional()?;
    raw.map(|row| {
        routine_send_record(
            &row.0,
            &row.1,
            row.2,
            &row.3,
            &row.4,
            &row.5,
            row.6.as_deref(),
            row.7.as_deref(),
            row.8.as_deref(),
            &row.9,
            &row.10,
        )
    })
    .transpose()
}

impl Store {
    /// Durably records an immutable routine-send plan before any work or delivery side effect.
    /// Exact retries return the existing stage. Reusing the operation ID for a changed payload
    /// fails with `CommandPayloadConflict`.
    pub fn begin_routine_send(
        &self,
        input: BeginRoutineSendInput,
        operation: &ProjectOperationRef,
    ) -> Result<RoutineSendIntent, StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        if input.payload_version != 1
            || input.payload_json.is_empty()
            || input.payload_json.len() > MAX_ROUTINE_SEND_PAYLOAD_BYTES
            || !serde_json::from_str::<serde_json::Value>(&input.payload_json)?.is_object()
        {
            return Err(StoreError::InvalidRoutineSendIntent);
        }
        let hash = payload_hash(
            "routine_send.intent.v1",
            &(project, input.payload_version, &input.payload_json),
        )?;
        let hash_text = hash.as_str();
        let version = i64::from(input.payload_version);
        let now = timestamp_text(Timestamp::now());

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
            let existing = load_routine_send(&transaction, project, input.operation_id)?;
            if let Some(existing) = existing {
                if existing.payload_version != input.payload_version
                    || existing.payload_hash != hash_text
                    || existing.payload_json != input.payload_json
                {
                    return Err(StoreError::CommandPayloadConflict);
                }
                transaction.commit()?;
                return Ok(existing);
            }
            let operation_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM routine_send_operations WHERE operation_id=?1",
                    [input.operation_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if operation_project.is_some() {
                return Err(StoreError::CommandPayloadConflict);
            }
            transaction.execute(
                "INSERT INTO routine_send_operations(
                    operation_id,project_id,payload_version,payload_json,payload_hash,stage,
                    created_at,updated_at
                 ) VALUES(?1,?2,?3,?4,?5,'intent_recorded',?6,?6)",
                params![
                    input.operation_id.to_string(),
                    project.to_string(),
                    version,
                    input.payload_json,
                    hash_text,
                    now,
                ],
            )?;
            let record = load_routine_send(&transaction, project, input.operation_id)?
                .ok_or(StoreError::MalformedRecord)?;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Loads one operation only through an authorized project operation reference.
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
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, String>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, i64>(11)?,
                    ))
                },
            )?;
            let mut records = rows.collect::<Result<Vec<_>, _>>()?;
            let has_more = records.len() > limit;
            if has_more {
                records.truncate(limit);
            }
            let next_sequence = if has_more {
                records.last().map(|row| row.11)
            } else {
                None
            };
            let items = records
                .into_iter()
                .map(|row| {
                    routine_send_record(
                        &row.0,
                        &row.1,
                        row.2,
                        &row.3,
                        &row.4,
                        &row.5,
                        row.6.as_deref(),
                        row.7.as_deref(),
                        row.8.as_deref(),
                        &row.9,
                        &row.10,
                    )
                })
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
    use tempfile::TempDir;

    fn intent(store: &Store, operation: &ProjectOperationRef, id: CommandId, text: &str) {
        store
            .begin_routine_send(
                BeginRoutineSendInput {
                    operation_id: id,
                    payload_version: 1,
                    payload_json: format!(r#"{{"request":"{text}"}}"#),
                },
                operation,
            )
            .unwrap();
    }

    #[test]
    fn routine_intent_replay_and_live_pages_are_project_scoped() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("routine-send.sqlite3")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "routine project")
            .unwrap();
        let foreign_project = ProjectId::new();
        store
            .create_project(CommandId::new(), foreign_project, "other project")
            .unwrap();
        let permit = store.begin_project_operation(project).unwrap();
        let operation = permit.as_ref();
        let first = CommandId::new();
        let second = CommandId::new();
        let later = CommandId::new();

        intent(&store, &operation, first, "first");
        intent(&store, &operation, second, "second");
        let first_page = store
            .list_unresolved_routine_sends(None, 1, &operation)
            .unwrap();
        assert!(first_page.has_more);
        assert_eq!(first_page.items[0].operation_id, first);
        let cursor = first_page.next.expect("first page has continuation");

        // Exact replay is idempotent. A changed frozen payload under the same operation is not.
        intent(&store, &operation, first, "first");
        assert!(matches!(
            store.begin_routine_send(
                BeginRoutineSendInput {
                    operation_id: first,
                    payload_version: 1,
                    payload_json: r#"{"request":"changed"}"#.to_owned(),
                },
                &operation,
            ),
            Err(StoreError::CommandPayloadConflict)
        ));

        // A live sweep includes later inserts after its cursor, with no timestamp tie ambiguity.
        intent(&store, &operation, later, "later");
        let second_intent = store.get_routine_send(second, &operation).unwrap().unwrap();
        let receipt = CommitReceipt {
            command_id: CommandId::new(),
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
                        operation_id: second,
                        payload_hash: &second_intent.payload_hash,
                    },
                    RoutineSendStage::GenerateAdmitted,
                    &receipt,
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
        let second_page = store
            .list_unresolved_routine_sends(Some(cursor), 2, &operation)
            .unwrap();
        assert!(!second_page.has_more);
        assert_eq!(
            second_page
                .items
                .iter()
                .map(|item| item.operation_id)
                .collect::<Vec<_>>(),
            vec![later]
        );

        let foreign_permit = store.begin_project_operation(foreign_project).unwrap();
        let foreign_operation = foreign_permit.as_ref();
        assert!(
            store
                .list_unresolved_routine_sends(None, 10, &foreign_operation)
                .unwrap()
                .items
                .is_empty()
        );
        assert!(
            store
                .get_routine_send(first, &foreign_operation)
                .unwrap()
                .is_none()
        );
        drop(foreign_permit);
        assert!(matches!(
            store.get_routine_send(first, &foreign_operation),
            Err(StoreError::InvalidOperationPermit)
        ));
    }
}
