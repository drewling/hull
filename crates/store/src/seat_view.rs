use super::{
    Actor, AggregateId, ArtifactRef, CommandId, Deserialize, DomainEvent, EventCursor,
    OptionalExtension, ProjectId, RunId, Scope, SeatId, Serialize, Store, StoreError, TaskId,
    Timestamp, Transaction, TransactionBehavior, append_event, params, parse_id,
};
use hull_core::{
    ExecutionState, LastActivity, SeatAttention, SeatTaskSummary, SeatView, SeatViewSnapshot,
    TranscriptCursor, TranscriptPage, TranscriptRecord, UsageBy, UsageSubject, UsageTotals,
    ViewAvailability,
};

mod queries;
mod run_queries;
mod start;

/// Run and optional pinned task-input artifact for one seat-history entry.
///
/// Store returns these in durable run insertion order, oldest first, so Runtime can attach a
/// task's original prompt to its earliest run before presenting the list newest first.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatTranscriptRunSource {
    pub run: RunId,
    pub state: super::RunState,
    pub task: Option<TaskId>,
    pub input: Option<ArtifactRef>,
}

const MAX_SEAT_VIEW_LIMIT: usize = 500;
const MAX_TRANSCRIPT_PAGE_LIMIT: usize = 100;
const MAX_TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;

/// Input for project-scoped native seat selection or creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnsureNativeSeatInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    /// Frozen candidate ID used only if no eligible seat is available.
    pub candidate: SeatId,
    /// Set only when the user explicitly chose a seat. Auto mode must pass `None`.
    pub explicitly_selected: Option<SeatId>,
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

pub(super) fn validate_seat_scope(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<(), StoreError> {
    match project {
        Some(project) => validate_project_seat(transaction, project, seat),
        None if seat == SeatId::HULL_LEAD => Ok(()),
        None => Err(StoreError::SeatNotFound),
    }
}

fn current_event_cursor(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
) -> Result<EventCursor, StoreError> {
    let cursor: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id IS ?1",
        [project.map(|project| project.to_string())],
        |row| row.get(0),
    )?;
    Ok(EventCursor::new(u64::try_from(cursor).map_err(
        |source| StoreError::caused(StoreError::MalformedRecord, source),
    )?))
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
    usage: UsageTotals,
) -> Result<SeatView, StoreError> {
    let (attention, current_run, current_task, route_label, execution, last_activity) =
        run_projection(transaction, project, seat)?;
    Ok(SeatView {
        project,
        seat,
        pod: ViewAvailability::Unsupported,
        display_name,
        execution,
        attention,
        current_task,
        current_run,
        route_label,
        last_activity,
        usage,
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
    let cursor = current_event_cursor(transaction, Some(project))?;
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
    let usage = crate::usage::usage_totals_in(transaction, project, UsageBy::Seat)?;
    let mut seats = Vec::with_capacity(seat_count);
    for row in rows {
        let (seat_text, name) = row?;
        let seat = parse_id::<SeatId>(&seat_text)?;
        let totals = usage
            .iter()
            .find(|totals| totals.subject == UsageSubject::Seat(seat))
            .copied()
            .unwrap_or(UsageTotals::empty(UsageSubject::Seat(seat)));
        seats.push(project_seat_view(transaction, project, seat, name, totals)?);
    }
    Ok(SeatViewSnapshot {
        project,
        cursor,
        observed_at,
        availability: ViewAvailability::Available(()),
        seats,
    })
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
) -> Result<SeatId, StoreError> {
    let mut statement = transaction.prepare("SELECT name FROM seats WHERE project_id=?1")?;
    let existing_names = statement
        .query_map([project.to_string()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    let name = (0..=existing_names.len())
        .map(|index| {
            if index == 0 {
                "Builder".to_owned()
            } else {
                format!("Builder {}", index.saturating_add(1))
            }
        })
        .find(|candidate| {
            !existing_names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate))
        })
        .unwrap_or_else(|| format!("Builder {}", existing_names.len().saturating_add(2)));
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
    let scope = Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    append_event(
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
    Ok(seat)
}

type RunProjection = (
    SeatAttention,
    ViewAvailability<Option<RunId>>,
    ViewAvailability<Option<SeatTaskSummary>>,
    ViewAvailability<Option<String>>,
    ExecutionState,
    LastActivity,
);

/// Last activity is when the newest run began: run IDs are UUIDv7 and carry their creation time.
fn run_started_at(run: &str) -> Result<LastActivity, StoreError> {
    Ok(Timestamp::from_uuid_v7(parse_id::<RunId>(run)?.as_uuid())
        .map_or(LastActivity::Unknown, LastActivity::At))
}

fn run_projection(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<RunProjection, StoreError> {
    let mut statement = transaction.prepare(
        // RunId is UUIDv7 (`Uuid::now_v7`), so their timestamp prefix provides
        // best-effort recency ordering for this display projection. Equal-timestamp ties are
        // arbitrary; this ordering is not used for authority or lifecycle decisions.
        "SELECT id,task_id,state FROM runs WHERE project_id=?1 AND seat_id=?2 AND state='running' ORDER BY id DESC LIMIT 2",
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
    let execution = if runs.is_empty() {
        ExecutionState::Idle
    } else {
        ExecutionState::Running
    };
    if runs.len() > 1 {
        return Ok((
            SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Blocked,
            },
            ViewAvailability::Unknown,
            ViewAvailability::Unknown,
            ViewAvailability::Unknown,
            execution,
            run_started_at(&runs[0].0)?,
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
        let (route_id, model): (String, String) = transaction.query_row(
            "SELECT route_id,model FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let route_label = Some(format!("{route_id} / {model}"));
        return Ok((
            SeatAttention::None,
            ViewAvailability::Available(Some(run)),
            ViewAvailability::Available(Some(SeatTaskSummary { id: task, title })),
            route_label.map_or(ViewAvailability::Unknown, |label| {
                ViewAvailability::Available(Some(label))
            }),
            execution,
            run_started_at(run_text)?,
        ));
    }
    idle_projection(transaction, project, seat)
}

/// Projection for a seat with no running run: attention comes from its newest run.
fn idle_projection(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<RunProjection, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT id,task_id,state FROM runs WHERE project_id=?1 AND seat_id=?2 ORDER BY id DESC LIMIT 1",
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
    let last_activity = match &latest {
        Some((run, _, _)) => run_started_at(run)?,
        None => LastActivity::NeverActive,
    };
    Ok((
        attention,
        ViewAvailability::Available(None),
        ViewAvailability::Available(None),
        ViewAvailability::Available(None),
        ExecutionState::Idle,
        last_activity,
    ))
}
