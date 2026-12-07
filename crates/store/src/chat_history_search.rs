use crate::{Store, StoreError, parse_id};
use hull_core::{ArtifactRef, Message, MessageId, ProjectId, RunId, SeatId};
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// Newest first by timestamp, with a stable tie-breaker within each source table.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ChatHistoryPosition {
    pub at: String,
    pub transcript: bool,
    pub row: i64,
}

pub enum ChatHistorySource {
    Transcript(Message),
    TaskInput {
        project: ProjectId,
        artifact: ArtifactRef,
    },
}

pub struct ChatHistoryCandidate {
    pub position: ChatHistoryPosition,
    pub run: RunId,
    pub seat: SeatId,
    pub seat_name: String,
    pub project: Option<ProjectId>,
    pub source: ChatHistorySource,
}

impl Store {
    /// Reads a bounded page of durable history, including cleared runs. Runtime opens pinned
    /// artifacts after this read releases the database. The cursor includes its starting row.
    ///
    /// # Errors
    /// Returns an error if the database or a persisted message or artifact reference is invalid.
    pub fn chat_history_candidates(
        &self,
        project: Option<ProjectId>,
        seat: Option<SeatId>,
        before: Option<&ChatHistoryPosition>,
        limit: u32,
    ) -> Result<Vec<ChatHistoryCandidate>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "WITH sources(at,transcript,source_row,run) AS (
                    SELECT t.created_at,1,t.id,r.id FROM transcripts t JOIN runs r ON r.id=t.run_id
                     WHERE (?1 IS NULL OR r.project_id=?1) AND (?2 IS NULL OR r.seat_id=?2)
                    UNION ALL
                    SELECT r.started_at,0,r.rowid,r.id FROM runs r JOIN tasks w ON w.id=r.task_id
                     WHERE w.execution_input_json IS NOT NULL
                       AND (?1 IS NULL OR r.project_id=?1) AND (?2 IS NULL OR r.seat_id=?2)
                       AND NOT EXISTS (SELECT 1 FROM runs prior WHERE prior.task_id=r.task_id
                           AND prior.seat_id=r.seat_id AND prior.rowid<r.rowid)
                 ), page AS MATERIALIZED (
                    SELECT * FROM sources WHERE ?3 IS NULL OR (at,transcript,source_row)<=(?3,?4,?5)
                     ORDER BY at DESC,transcript DESC,source_row DESC LIMIT ?6
                 )
                 SELECT p.at,p.transcript,p.source_row,r.id,s.id,s.name,r.project_id,
                        CASE WHEN p.transcript THEN t.message_json ELSE w.execution_input_json END
                   FROM page p JOIN runs r ON r.id=p.run JOIN seats s ON s.id=r.seat_id
                   LEFT JOIN transcripts t ON p.transcript AND t.id=p.source_row
                   LEFT JOIN tasks w ON NOT p.transcript AND w.id=r.task_id
                  ORDER BY p.at DESC,p.transcript DESC,p.source_row DESC",
            )?;
            let mut rows = statement.query(params![
                project.map(|id| id.to_string()),
                seat.map(|id| id.to_string()),
                before.map(|p| &p.at),
                before.map(|p| p.transcript),
                before.map(|p| p.row),
                limit,
            ])?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                let position = ChatHistoryPosition {
                    at: row.get(0)?,
                    transcript: row.get(1)?,
                    row: row.get(2)?,
                };
                let project = row
                    .get::<_, Option<String>>(6)?
                    .as_deref()
                    .map(parse_id)
                    .transpose()?;
                let json: String = row.get(7)?;
                let source = if position.transcript {
                    ChatHistorySource::Transcript(serde_json::from_str(&json)?)
                } else {
                    ChatHistorySource::TaskInput {
                        project: project
                            .ok_or(crate::PersistenceError::MalformedRecord)
                            .map_err(StoreError::Persistence)?,
                        artifact: serde_json::from_str(&json)?,
                    }
                };
                page.push(ChatHistoryCandidate {
                    position,
                    run: parse_id(&row.get::<_, String>(3)?)?,
                    seat: parse_id(&row.get::<_, String>(4)?)?,
                    seat_name: row.get(5)?,
                    project,
                    source,
                });
            }
            Ok(page)
        })
    }

    /// Checks whether the transcript already carries this task-input message, including retries.
    ///
    /// # Errors
    /// Returns an error when the database read fails.
    pub fn task_transcript_contains(
        &self,
        run: RunId,
        message: MessageId,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM transcripts t JOIN runs r ON r.id=t.run_id
                    JOIN runs origin ON origin.task_id=r.task_id AND origin.seat_id=r.seat_id
                    WHERE origin.id=?1 AND t.message_id=?2)",
                params![run.to_string(), message.to_string()],
                |row| row.get(0),
            )?)
        })
    }
}
