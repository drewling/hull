use super::{
    Deserialize, OptionalExtension, ProjectId, RunId, SeatId, Serialize, Store, StoreError, TaskId,
    Timestamp, Transaction, TransactionBehavior, params, parse_id,
};
use hull_core::{
    ExecutionState, LastActivity, SeatAttention, SeatTaskSummary, SeatView, SeatViewSnapshot,
    TranscriptCursor, TranscriptMessageBlock, TranscriptPage, UsageBy, UsageSubject, UsageTotals,
    ViewError,
};

pub(crate) mod active_work;
mod queries;
mod run_queries;
pub(crate) use run_queries::capture_final_reply;
pub use run_queries::{TaskResultCursor, TaskResultPage, TaskResultPageRequest};
mod start;
mod transcript_fragments;

/// Run and optional pinned task-input artifact for one seat-history entry.
///
/// Store returns these in durable run insertion order, oldest first, so Runtime can attach a
/// task's original prompt to its earliest run before presenting the list newest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeatTranscriptRunSource {
    pub run: RunId,
    pub state: super::RunState,
    pub task: Option<TaskId>,
    pub input: Option<Vec<hull_core::Message>>,
    pub started_at: hull_core::Timestamp,
    /// Who asked for the fresh start this run began with, and why.
    pub fresh_start: Option<String>,
}

const MAX_SEAT_VIEW_LIMIT: usize = 500;
const MAX_TRANSCRIPT_PAGE_LIMIT: usize = 100;
const MAX_TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;

/// Input for project-scoped native seat selection or creation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnsureNativeSeatInput {
    pub project: ProjectId,
    /// Frozen candidate ID used only if no eligible seat is available.
    pub candidate: SeatId,
    /// Set only when the user explicitly chose a seat. Auto mode must pass `None`.
    pub explicitly_selected: Option<SeatId>,
    pub initial_model: Option<hull_core::SeatModelRoute>,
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
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let seat_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
        params![seat.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if !seat_exists {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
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
        None => {
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id IS NULL)",
                [seat.to_string()],
                |row| row.get(0),
            )?;
            if exists {
                Ok(())
            } else {
                Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
            }
        }
    }
}

pub(super) fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp.to_string()
}

pub(super) fn escape_c0_and_del(name: &str) -> String {
    let mut label = String::with_capacity(name.len());
    for character in name.chars() {
        if matches!(character, '\0'..='\u{1f}' | '\u{7f}') {
            label.extend(character.escape_default());
        } else {
            label.push(character);
        }
    }
    label
}

fn project_seat_view(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    identity: (&str, Option<String>),
    pod: Option<hull_core::SeatPod>,
    usage: UsageTotals,
) -> Result<SeatView, StoreError> {
    let (attention, current_run, current_task, route_label, execution, last_activity) =
        run_projection(transaction, project, seat)?;
    let label = escape_c0_and_del(identity.0);
    Ok(SeatView {
        project,
        seat,
        pod,
        display_name: label,
        icon: identity.1,
        execution,
        attention,
        current_task,
        current_run,
        // Background commands live in Runtime, which fills this in.
        background_run: None,
        route_label,
        last_activity,
        usage,
    })
}

pub(crate) fn seat_view_snapshot_in_transaction(
    transaction: &Transaction<'_>,
    project: ProjectId,
    limit: usize,
) -> Result<SeatViewSnapshot, StoreError> {
    if limit == 0 || limit > MAX_SEAT_VIEW_LIMIT {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let project_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !project_exists {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM seats WHERE project_id=?1",
        [project.to_string()],
        |row| row.get(0),
    )?;
    let seat_count = usize::try_from(count).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    if seat_count > limit {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let observed_at = Timestamp::now();
    // Seats without a pod come first, then each pod's seats together in pod creation order.
    let mut statement = transaction.prepare(
        "SELECT seats.id,seats.name,seats.icon,pods.id,pods.name FROM seats LEFT JOIN pods ON pods.id=seats.pod_id
         WHERE seats.project_id=?1 ORDER BY pods.id IS NOT NULL,pods.created_at,pods.id,seats.created_at,seats.id",
    )?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    let usage = crate::usage::usage_totals_in(transaction, project, UsageBy::Seat, None)?;
    let mut seats = Vec::with_capacity(seat_count);
    for row in rows {
        let (seat_text, name, icon, pod_id, pod_name) = row?;
        let seat = parse_id::<SeatId>(&seat_text)?;
        let pod = match (pod_id, pod_name) {
            (Some(id), Some(name)) => Some(hull_core::SeatPod {
                id: parse_id(&id)?,
                name: escape_c0_and_del(&name),
            }),
            _ => None,
        };
        let totals = usage
            .iter()
            .find(|totals| totals.subject == UsageSubject::Seat(seat))
            .copied()
            .unwrap_or(UsageTotals::empty(UsageSubject::Seat(seat)));
        seats.push(project_seat_view(
            transaction,
            project,
            seat,
            (&name, icon),
            pod,
            totals,
        )?);
    }
    Ok(SeatViewSnapshot {
        project,
        observed_at,
        availability: Ok(()),
        seats,
    })
}

pub(crate) fn seat_view_page_in_transaction(
    transaction: &Transaction<'_>,
    project: ProjectId,
    after: Option<&hull_core::ProjectSeatCursor>,
    limit: usize,
) -> Result<hull_core::SeatViewPage, StoreError> {
    if limit == 0
        || limit > MAX_SEAT_VIEW_LIMIT
        || after.is_some_and(|cursor| cursor.project != project)
    {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    if after.is_none()
        && transaction.query_row(
            "SELECT COUNT(*) <= ?2 FROM seats WHERE project_id=?1",
            rusqlite::params![
                project.to_string(),
                i64::try_from(limit).map_err(|error| StoreError::caused(
                    StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                    error
                ))?
            ],
            |row| row.get::<_, bool>(0),
        )?
    {
        let snapshot = seat_view_snapshot_in_transaction(transaction, project, limit)?;
        return Ok(hull_core::SeatViewPage {
            project: snapshot.project,
            observed_at: snapshot.observed_at,
            availability: snapshot.availability,
            seats: snapshot.seats,
            next_cursor: None,
        });
    }
    let mut statement = transaction.prepare("SELECT seats.id,seats.name,seats.icon,pods.id,pods.name,seats.created_at FROM seats LEFT JOIN pods ON pods.id=seats.pod_id WHERE seats.project_id=?1 AND (?2 IS NULL OR seats.created_at>?2 OR (seats.created_at=?2 AND seats.id>?3)) ORDER BY seats.created_at,seats.id LIMIT ?4")?;
    let rows = statement.query_map(
        rusqlite::params![
            project.to_string(),
            after.map(|c| c.created_at.as_str()),
            after.map(|c| c.seat.to_string()),
            i64::try_from(limit + 1).map_err(|e| StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                e
            ))?
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
            ))
        },
    )?;
    let usage = crate::usage::usage_totals_in(transaction, project, UsageBy::Seat, None)?;
    let mut seats = Vec::with_capacity(limit);
    let mut next_cursor = None;
    for row in rows {
        let (seat_text, name, icon, pod_id, pod_name, created_at) = row?;
        if seats.len() == limit {
            break;
        }
        let seat = parse_id::<SeatId>(&seat_text)?;
        let pod = match (pod_id, pod_name) {
            (Some(id), Some(name)) => Some(hull_core::SeatPod {
                id: parse_id(&id)?,
                name: escape_c0_and_del(&name),
            }),
            _ => None,
        };
        let totals = usage
            .iter()
            .find(|totals| totals.subject == UsageSubject::Seat(seat))
            .copied()
            .unwrap_or(UsageTotals::empty(UsageSubject::Seat(seat)));
        seats.push(project_seat_view(
            transaction,
            project,
            seat,
            (&name, icon),
            pod,
            totals,
        )?);
        next_cursor = Some(hull_core::ProjectSeatCursor {
            project,
            created_at,
            seat,
        });
    }
    let has_more: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM seats WHERE project_id=?1 AND (?2 IS NULL OR created_at>?2 OR (created_at=?2 AND id>?3)))", rusqlite::params![project.to_string(), next_cursor.as_ref().map(|c| c.created_at.as_str()), next_cursor.as_ref().map(|c| c.seat.to_string())], |row| row.get(0))?;
    Ok(hull_core::SeatViewPage {
        project,
        observed_at: Timestamp::now(),
        availability: Ok(()),
        seats,
        next_cursor: has_more.then_some(next_cursor).flatten(),
    })
}

pub(super) fn ensure_project_active(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<(), StoreError> {
    if crate::project_work::project_is_archived_in(transaction, project)? {
        return Err(StoreError::Project(crate::ProjectErrorKind::Archived));
    }
    Ok(())
}

fn create_native_assistant(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    initial_model: Option<hull_core::SeatModelRoute>,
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
    let model = initial_model
        .map(|route| {
            hull_core::SeatModelRoute::new(route.route_id)
                .map_err(|_| {
                    StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
                        crate::SeatInputKind::ModelRoute,
                    ))
                })
                .and_then(|target| serde_json::to_string(&target).map_err(StoreError::from))
        })
        .transpose()?;
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at,model_route_current_json) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            seat.to_string(),
            project.to_string(),
            name,
            role,
            timestamp_text(created_at),
            model
        ],
    )?;
    Ok(seat)
}

type RunProjection = (
    SeatAttention,
    Result<Option<RunId>, ViewError>,
    Result<Option<SeatTaskSummary>, ViewError>,
    Result<Option<String>, ViewError>,
    ExecutionState,
    LastActivity,
);

/// When the run last made saved progress: its end, else its newest transcript row, else its start.
/// `rewound=0` is spelled as `transcripts_visible_sequence` declares it, so this reads one index
/// entry however long the transcript is.
fn run_last_activity(transaction: &Transaction<'_>, run: &str) -> Result<LastActivity, StoreError> {
    let at: String = transaction.query_row(
        "SELECT COALESCE(ended_at,
            (SELECT created_at FROM transcripts WHERE run_id=runs.id AND rewound=0
             ORDER BY sequence DESC LIMIT 1),
            started_at) FROM runs WHERE id=?1",
        [run],
        |row| row.get(0),
    )?;
    crate::parse_timestamp(&at).map(LastActivity::At)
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
            Err(ViewError::Unknown),
            Err(ViewError::Unknown),
            Err(ViewError::Unknown),
            execution,
            run_last_activity(transaction, &runs[0].0)?,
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
            Ok(Some(run)),
            Ok(Some(SeatTaskSummary { id: task, title })),
            route_label.map_or(Err(ViewError::Unknown), |label| Ok(Some(label))),
            execution,
            run_last_activity(transaction, run_text)?,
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
        "SELECT id,task_id,state FROM runs WHERE project_id=?1 AND seat_id=?2 AND NOT rewound ORDER BY id DESC LIMIT 1",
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
        Some((run, _, _)) => run_last_activity(transaction, run)?,
        None => LastActivity::NeverActive,
    };
    Ok((
        attention,
        Ok(None),
        Ok(None),
        Ok(None),
        ExecutionState::Idle,
        last_activity,
    ))
}
