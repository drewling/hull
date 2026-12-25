use crate::{Store, StoreError, parse_id};
use hull_core::{Message, MessageId, ProjectId, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, params};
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
    TaskInput(Vec<Message>),
}

pub struct ChatHistoryCandidate {
    pub position: ChatHistoryPosition,
    pub run: RunId,
    pub seat: SeatId,
    pub seat_name: String,
    pub project: Option<ProjectId>,
    pub source: ChatHistorySource,
}

/// A seat's run with the task it served, who asked for it and the earlier run it retried.
pub struct RecentRun {
    /// Cursor to continue after this run.
    pub row: i64,
    pub run: RunId,
    pub task: Option<TaskId>,
    pub state: RunState,
    pub route_id: String,
    pub model: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    /// The seat whose message created the task; unknown for the user's own and older tasks.
    pub requester: Option<(SeatId, Option<String>)>,
    /// The previous run of the same task on this seat, which this run continued.
    pub retry_of: Option<RunId>,
    pub resumed_from: Option<RunId>,
    pub decision: Option<String>,
}

/// Compact outcome metadata from a run's tool transcript. It excludes tool arguments, result
/// bodies, and run errors.
pub struct ToolRunSummary {
    pub calls: usize,
    pub failures: usize,
    pub failed: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct ToolTranscript {
    content: Vec<ToolBlock>,
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
enum ToolBlock {
    Text {},
    Image {},
    File {},
    ToolCall {
        id: String,
        name: String,
    },
    ToolResult {
        call_id: String,
        outcome: StoredToolOutcome,
    },
}

#[derive(Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
enum StoredToolOutcome {
    Success {},
    Error { code: String },
    Denied {},
    Cancelled,
}

/// A run's owner and project, for scope checks before its transcript is read.
pub struct RunScope {
    pub seat: SeatId,
    pub project: Option<ProjectId>,
    pub state: RunState,
}

impl Store {
    /// Reads one run's scope; `None` when the run does not exist or was rewound.
    ///
    /// # Errors
    /// Returns an error if the database or a persisted value is invalid.
    pub fn run_scope(&self, run: RunId) -> Result<Option<RunScope>, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(String, Option<String>, String)> = connection
                .query_row(
                    "SELECT seat_id,project_id,state FROM runs WHERE id=?1 AND NOT rewound",
                    [run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            row.map(|(seat, project, state)| {
                Ok(RunScope {
                    seat: parse_id(&seat)?,
                    project: project.as_deref().map(parse_id).transpose()?,
                    state: crate::runs::parse_run_state(&state)?,
                })
            })
            .transpose()
        })
    }

    /// Reads up to `limit` of a run's transcript records after `after` (from the start when `None`), in order.
    ///
    /// # Errors
    /// Returns an error if the database or a persisted message is invalid.
    pub fn run_transcript_after(
        &self,
        run: RunId,
        after: Option<u64>,
        limit: u32,
    ) -> Result<Vec<hull_core::TranscriptRecord>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT sequence,message_json,created_at FROM transcripts
                  WHERE run_id=?1 AND NOT rewound AND (?2 IS NULL OR sequence>?2) ORDER BY sequence LIMIT ?3",
            )?;
            let rows = statement
                .query_map(
                    params![
                        run.to_string(),
                        after.map(|after| i64::try_from(after).unwrap_or(i64::MAX)),
                        limit
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            crate::transcript::decode_transcripts(run, rows)
        })
    }

    /// Reads a bounded page of a seat's runs, newest first, with no transcript content.
    /// `before` is the `row` of the last run already read.
    ///
    /// # Errors
    /// Returns an error if the database or a persisted value is invalid.
    pub fn seat_recent_runs(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<RecentRun>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT r.rowid,r.id,r.task_id,r.state,r.route_id,r.model,r.started_at,r.ended_at,
                        t.requester_seat,(SELECT name FROM seats WHERE id=t.requester_seat),
                        (SELECT CASE WHEN prior.state IN ('failed','interrupted') THEN prior.id END
                           FROM runs prior WHERE prior.task_id=r.task_id AND prior.seat_id=r.seat_id
                            AND prior.rowid<r.rowid AND NOT prior.rewound AND wake.decision_id IS NULL
                           ORDER BY prior.rowid DESC LIMIT 1),
                        wake.source_run_id, wake.continuation_context
                   FROM runs r LEFT JOIN tasks t ON t.id=r.task_id
                   LEFT JOIN wake_intents wake ON wake.delivered_run_id=r.id AND wake.decision_id IS NOT NULL
                  WHERE r.seat_id=?1 AND NOT r.rewound AND (?2 IS NULL OR r.project_id=?2)
                    AND (?3 IS NULL OR r.rowid<?3)
                  ORDER BY r.rowid DESC LIMIT ?4",
            )?;
            let mut rows = statement.query(params![
                seat.to_string(),
                project.map(|id| id.to_string()),
                before,
                limit,
            ])?;
            let mut runs = Vec::new();
            while let Some(row) = rows.next()? {
                let id = |index| -> Result<Option<String>, StoreError> { Ok(row.get(index)?) };
                runs.push(RecentRun {
                    row: row.get(0)?,
                    run: parse_id(&row.get::<_, String>(1)?)?,
                    task: id(2)?.as_deref().map(parse_id).transpose()?,
                    state: crate::runs::parse_run_state(&row.get::<_, String>(3)?)?,
                    route_id: row.get(4)?,
                    model: row.get(5)?,
                    started_at: row.get(6)?,
                    ended_at: row.get(7)?,
                    requester: id(8)?
                        .as_deref()
                        .map(parse_id)
                        .transpose()?
                        .map(|seat| row.get(9).map(|name| (seat, name)))
                        .transpose()?,
                    retry_of: id(10)?.as_deref().map(parse_id).transpose()?,
                    resumed_from: id(11)?.as_deref().map(parse_id).transpose()?,
                    decision: id(12)?.map(|context| {
                        let data:serde_json::Value=serde_json::from_str(&context)?;
                        Ok::<_,StoreError>(if data["kind"]=="cancelled" {
                            "Cancelled without an answer".to_owned()
                        } else {
                            let source=if data["source"]=="away" {"Away"} else {"Manual"};
                            format!("{source} answer · {}",data["selected_option"].as_str().unwrap_or_default())
                        })
                    }).transpose()?,
                });
            }
            Ok(runs)
        })
    }

    /// Summarizes tool calls without reading their arguments or result bodies.
    ///
    /// # Errors
    /// Returns a database error when the persisted transcript cannot be read.
    pub fn run_tool_summary(
        &self,
        run: RunId,
        failed_limit: usize,
    ) -> Result<ToolRunSummary, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT message_json FROM transcripts
                  WHERE run_id=?1 AND NOT rewound ORDER BY sequence",
            )?;
            let mut rows = statement.query(params![run.to_string()])?;
            let mut calls = std::collections::HashMap::new();
            let (mut call_count, mut failures, mut failed) = (0, 0, Vec::new());
            while let Some(row) = rows.next()? {
                let message = row.get_ref(0)?.as_str().map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
                let transcript: ToolTranscript = serde_json::from_str(message)?;
                for block in transcript.content {
                    match block {
                        ToolBlock::ToolCall { id, name } => {
                            calls.insert(id, name);
                            call_count += 1;
                        }
                        ToolBlock::ToolResult { call_id, outcome } => {
                            let tool = calls.remove(&call_id).unwrap_or_default();
                            if let StoredToolOutcome::Error { code } = outcome {
                                failures += 1;
                                if failed.len() < failed_limit {
                                    failed.push((tool, code));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(ToolRunSummary {
                calls: call_count,
                failures,
                failed,
            })
        })
    }

    /// Reads a bounded page of durable history, including cleared runs but not removed seats. The
    /// cursor includes its starting row.
    ///
    /// # Errors
    /// Returns an error if the database or a persisted message is invalid.
    pub fn chat_history_candidates(
        &self,
        project: Option<ProjectId>,
        seat: Option<SeatId>,
        before: Option<&ChatHistoryPosition>,
        limit: u32,
    ) -> Result<Vec<ChatHistoryCandidate>, StoreError> {
        // "~" sorts after every timestamp, so the first page needs no separate query.
        let (at, transcript, row) = before.map_or(("~", true, i64::MAX), |before| {
            (before.at.as_str(), before.transcript, before.row)
        });
        self.with_connection(|connection| {
            // Each source walks its time index and stops at the limit. Removed seats have no name
            // and are not searched, so they are joined out before the limit, not after it.
            let mut statement = connection.prepare(
                "SELECT * FROM (
                    SELECT t.created_at,1,t.id,r.id,s.id,s.name,r.project_id,t.message_json
                      FROM transcripts t CROSS JOIN runs r ON r.id=t.run_id
                     CROSS JOIN seats s ON s.id=r.seat_id
                     WHERE NOT r.rewound AND NOT t.rewound
                       AND (?1 IS NULL OR r.project_id=?1) AND (?2 IS NULL OR r.seat_id=?2)
                       AND t.created_at<=?3 AND (t.created_at<?3 OR (?4 AND t.id<=?5))
                     ORDER BY t.created_at DESC,t.id DESC LIMIT ?6
                 )
                 UNION ALL
                 SELECT * FROM (
                    SELECT r.started_at,0,r.rowid,r.id,s.id,s.name,r.project_id,w.input_json
                      FROM runs r CROSS JOIN tasks w ON w.id=r.task_id
                     CROSS JOIN seats s ON s.id=r.seat_id
                     WHERE w.input_json IS NOT NULL AND NOT r.rewound
                       AND (?1 IS NULL OR r.project_id=?1) AND (?2 IS NULL OR r.seat_id=?2)
                       AND r.started_at<=?3 AND (r.started_at<?3 OR ?4 OR r.rowid<=?5)
                       AND NOT EXISTS (SELECT 1 FROM runs prior WHERE prior.task_id=r.task_id
                           AND prior.seat_id=r.seat_id AND prior.rowid<r.rowid AND NOT prior.rewound)
                     ORDER BY r.started_at DESC,r.rowid DESC LIMIT ?6
                 )
                 ORDER BY 1 DESC,2 DESC,3 DESC LIMIT ?6",
            )?;
            let mut rows = statement.query(params![
                project.map(|id| id.to_string()),
                seat.map(|id| id.to_string()),
                at,
                transcript,
                row,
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
                    ChatHistorySource::TaskInput(serde_json::from_str(&json)?)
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
