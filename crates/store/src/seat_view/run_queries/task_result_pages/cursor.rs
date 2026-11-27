use super::{TaskResultScanCandidate, TaskResultScope, TaskTextStreamCursor, TaskTranscriptRow};
use crate::{StoreError, cursor_signing::CursorKeyFile};
use hull_core::{AttemptId, MessageId, ProjectId, RunId, SeatId, TaskId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskResultCursor {
    Scan {
        version: u8,
        project: ProjectId,
        task: TaskId,
        caller_run: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_attempt: Option<AttemptId>,
        caller_owner: SeatId,
        target_run: RunId,
        high_water_sequence: u64,
        next_sequence: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        candidate: Option<TaskResultScanCandidate>,
        #[serde(skip_serializing_if = "String::is_empty")]
        mac: String,
    },
    Text {
        version: u8,
        project: ProjectId,
        task: TaskId,
        caller_run: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_attempt: Option<AttemptId>,
        caller_owner: SeatId,
        target_run: RunId,
        high_water_sequence: u64,
        sequence: u64,
        message: MessageId,
        row_id: i64,
        serialized_length: u64,
        text_length: u64,
        text_offset: u64,
        raw_offset: u64,
        string_end: u64,
        after_block_offset: u64,
        in_text_string: bool,
        #[serde(skip_serializing_if = "String::is_empty")]
        mac: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TaskResultScanCursor {
    pub(crate) scope: TaskResultScope,
    pub(crate) next_sequence: Option<u64>,
    pub(crate) candidate: Option<TaskResultScanCandidate>,
}

impl TaskResultCursor {
    pub(super) fn scan(cursor: &TaskResultScanCursor) -> Self {
        let scope = cursor.scope;
        Self::Scan {
            version: scope_version(scope),
            project: scope.project,
            task: scope.task,
            caller_run: scope.caller_run,
            caller_attempt: scope.caller_attempt,
            caller_owner: scope.caller_owner,
            target_run: scope.target_run,
            high_water_sequence: scope.high_water_sequence,
            next_sequence: cursor.next_sequence,
            candidate: cursor.candidate.clone(),
            mac: String::new(),
        }
    }

    pub(super) fn text(
        scope: TaskResultScope,
        row: &TaskTranscriptRow,
        text_length: u64,
        text_offset: u64,
        stream: TaskTextStreamCursor,
    ) -> Self {
        Self::Text {
            version: scope_version(scope),
            project: scope.project,
            task: scope.task,
            caller_run: scope.caller_run,
            caller_attempt: scope.caller_attempt,
            caller_owner: scope.caller_owner,
            target_run: scope.target_run,
            high_water_sequence: scope.high_water_sequence,
            sequence: row.sequence,
            message: row.message,
            row_id: row.row_id,
            serialized_length: row.serialized_length,
            text_length,
            text_offset,
            raw_offset: stream.raw_offset,
            string_end: stream.string_end,
            after_block_offset: stream.after_block_offset,
            in_text_string: stream.in_text_string,
            mac: String::new(),
        }
    }

    pub(crate) fn sign(&mut self, key_file: &CursorKeyFile) -> Result<(), StoreError> {
        if self.version() != scope_version(self.scope()) {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        self.set_mac(String::new());
        let payload = self.unsigned_payload()?;
        let mac = key_file.sign(&payload)?;
        self.set_mac(mac);
        Ok(())
    }

    pub(crate) fn verify(&self, key_file: &CursorKeyFile) -> Result<(), StoreError> {
        if self.version() != scope_version(self.scope()) {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        let payload = self.unsigned_payload()?;
        key_file.verify(&payload, self.mac())
    }

    pub(crate) fn scope(&self) -> TaskResultScope {
        match self {
            Self::Scan {
                project,
                task,
                caller_run,
                caller_attempt,
                caller_owner,
                target_run,
                high_water_sequence,
                ..
            }
            | Self::Text {
                project,
                task,
                caller_run,
                caller_attempt,
                caller_owner,
                target_run,
                high_water_sequence,
                ..
            } => TaskResultScope {
                caller_run: *caller_run,
                caller_attempt: *caller_attempt,
                caller_owner: *caller_owner,
                project: *project,
                task: *task,
                target_run: *target_run,
                high_water_sequence: *high_water_sequence,
            },
        }
    }

    pub(crate) fn scan_cursor(&self) -> Result<TaskResultScanCursor, StoreError> {
        match self {
            Self::Scan {
                project,
                task,
                caller_run,
                caller_attempt,
                caller_owner,
                target_run,
                high_water_sequence,
                next_sequence,
                candidate,
                ..
            } => Ok(TaskResultScanCursor {
                scope: TaskResultScope {
                    caller_run: *caller_run,
                    caller_attempt: *caller_attempt,
                    caller_owner: *caller_owner,
                    project: *project,
                    task: *task,
                    target_run: *target_run,
                    high_water_sequence: *high_water_sequence,
                },
                next_sequence: *next_sequence,
                candidate: candidate.clone(),
            }),
            Self::Text { .. } => Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor)),
        }
    }

    pub(super) fn unsigned_payload(&self) -> Result<Vec<u8>, StoreError> {
        let mut unsigned = self.clone();
        unsigned.set_mac(String::new());
        serde_json::to_vec(&unsigned).map_err(StoreError::from)
    }

    fn version(&self) -> u8 {
        match self {
            Self::Scan { version, .. } | Self::Text { version, .. } => *version,
        }
    }

    fn mac(&self) -> &str {
        match self {
            Self::Scan { mac, .. } | Self::Text { mac, .. } => mac,
        }
    }

    fn set_mac(&mut self, value: String) {
        match self {
            Self::Scan { mac, .. } | Self::Text { mac, .. } => *mac = value,
        }
    }
}

fn scope_version(scope: TaskResultScope) -> u8 {
    if scope.caller_attempt.is_some() { 4 } else { 3 }
}
