use hull_core::{
    Actor, AdvanceDecisionRouteInput, AnswerDecisionInput, AttemptId, CreateDecisionInput,
    DecisionBlockerPin, DecisionId, DecisionInboxFilter, DecisionInboxPage, DecisionRequest,
    DecisionScope, DecisionSnapshot, DecisionSource, DecisionState, DecisionUrgency, ProjectId,
    RunId, SeatId, TaskId,
};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::StoreError;

mod create;

const MAX_DECISION_PAGE: usize = 100;

/// Creates a decision from the exact active run attempt that asked the user.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateDecisionForRunInput {
    pub source: DecisionSource,
    pub actor: Actor,
    pub owner: SeatId,
    pub request: DecisionRequest,
}

/// Atomically interrupts a run and creates its user-facing stuck decision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StopRunWithDecisionInput {
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
    pub decision: DecisionRequest,
}

/// Authorization and target scope for one decision read.
#[derive(Clone, Copy)]
pub struct DecisionReadScope<'a> {
    authorized_projects: &'a [ProjectId],
    include_host: bool,
    project: Option<ProjectId>,
}

impl<'a> DecisionReadScope<'a> {
    /// Creates a decision read scope from the caller's authorized projects and target.
    #[must_use]
    pub const fn new(
        authorized_projects: &'a [ProjectId],
        include_host: bool,
        project: Option<ProjectId>,
    ) -> Self {
        Self {
            authorized_projects,
            include_host,
            project,
        }
    }
}

pub use hull_core::{DecisionHistoryPage, DecisionRecord};

mod answer_authority;
mod commands;
mod correction;
mod queries;
mod triage;
mod triage_status;

pub use triage::{AwayTriageClaim, AwayTriageClaimMode};

fn canonical_projects(
    projects: &[ProjectId],
    include_host: bool,
) -> Result<Vec<ProjectId>, StoreError> {
    if projects.is_empty() && !include_host {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let mut canonical = projects.to_vec();
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn validate_read_context(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
) -> Result<String, StoreError> {
    if projects.is_empty() {
        return Ok("[]".into());
    }
    let project_ids = serde_json::to_string(projects)?;
    let found: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM projects WHERE id IN (
            SELECT value FROM json_each(?1)
        )",
        [&project_ids],
        |row| row.get(0),
    )?;
    let found = usize::try_from(found).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    if found != projects.len() {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    Ok(project_ids)
}

fn validate_snapshot_scope(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
) -> Result<(), StoreError> {
    match snapshot.request.scope {
        DecisionScope::Host => Ok(()),
        DecisionScope::Project(scope) => crate::validate_scope_parents(transaction, &scope),
    }
}

fn validate_decision_seat(
    transaction: &Transaction<'_>,
    scope: DecisionScope,
    seat: SeatId,
) -> Result<(), StoreError> {
    match scope {
        DecisionScope::Project(scope) => {
            crate::validate_seat_membership(transaction, scope.project(), seat)
        }
        DecisionScope::Host => {
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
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

fn validate_linked_work(
    transaction: &Transaction<'_>,
    request: &DecisionRequest,
    task: TaskId,
) -> Result<(), StoreError> {
    let scope = crate::work_scope(transaction, task)?;
    if request.scope != DecisionScope::Project(scope) {
        return Err(StoreError::Decision(
            crate::DecisionErrorKind::InvalidPayload,
        ));
    }
    Ok(())
}

fn load_blocker_pin(
    transaction: &Transaction<'_>,
    request: &DecisionRequest,
    task: TaskId,
) -> Result<DecisionBlockerPin, StoreError> {
    validate_linked_work(transaction, request, task)?;
    let row: Option<(String, String, Option<String>)> = transaction
        .query_row(
            "SELECT owner,state,blocked_reason FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((owner_text, state, reason)) = row else {
        return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
    };
    if state != "pending"
        || reason
            .as_deref()
            .is_none_or(|reason| reason.trim().is_empty())
    {
        return Err(StoreError::Work(crate::WorkErrorKind::Blocked));
    }
    let owner = crate::parse_id::<SeatId>(&owner_text)?;
    Ok(DecisionBlockerPin { task, owner })
}

#[derive(Clone, Copy)]
enum DecisionActivity<'a> {
    Opened,
    Routed {
        reason: Option<&'a str>,
    },
    Answered {
        label: &'a str,
        reason: Option<&'a str>,
    },
}

fn append_decision_activity(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    actor: Actor,
    action: DecisionActivity<'_>,
) -> Result<i64, StoreError> {
    let seat = match actor {
        Actor::Seat(seat) => Some(seat.to_string()),
        Actor::User | Actor::System => None,
    };
    let (kind, label, reason) = match action {
        DecisionActivity::Opened => ("decision_opened", None, None),
        DecisionActivity::Routed { reason } => ("decision_routed", None, reason),
        DecisionActivity::Answered { label, reason } => ("decision_answered", Some(label), reason),
    };
    let label = label.map(|text| text.chars().take(512).collect::<String>());
    let reason = reason.map(|text| text.chars().take(512).collect::<String>());
    let summary = serde_json::json!({ "answer_label": label, "reason": reason }).to_string();
    transaction.execute(
        "INSERT INTO activity(at,project_id,seat_id,kind,ref_id,summary_json) VALUES(?1,?2,?3,?4,?5,?6)",
        params![crate::timestamp_text(hull_core::Timestamp::now()), snapshot.request.scope.project().map(|project| project.to_string()), seat, kind, snapshot.request.id.to_string(), summary],
    )?;
    Ok(transaction.last_insert_rowid())
}

fn insert_snapshot(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
) -> Result<(), StoreError> {
    let request = &snapshot.request;
    let urgency = match request.urgency {
        DecisionUrgency::Urgent => "urgent",
        DecisionUrgency::Normal => "normal",
    };
    let state = match request.state {
        DecisionState::Open => "open",
        DecisionState::Answered => "answered",
        DecisionState::Cancelled => "cancelled",
    };
    let holder = request
        .current_holder()
        .map(|actor| serde_json::to_string(&actor))
        .transpose()?
        .unwrap_or_else(|| "null".to_owned());
    let (source_run, source_attempt, source_message, source_call) = match snapshot.source {
        Some(DecisionSource::Run { run, attempt }) => {
            (Some(run.to_string()), Some(attempt.get()), None, None)
        }
        Some(DecisionSource::ToolCall {
            run,
            attempt,
            assistant_message,
            call,
        }) => (
            Some(run.to_string()),
            Some(attempt.get()),
            Some(assistant_message.to_string()),
            Some(call.to_string()),
        ),
        None => (None, None, None, None),
    };
    let (mission, slice) = match request.scope {
        DecisionScope::Host => (None, None),
        DecisionScope::Project(scope) => (scope.mission(), scope.slice()),
    };
    let question_kind = match request.question_kind {
        hull_core::DecisionQuestionKind::Choose => "choose",
        hull_core::DecisionQuestionKind::ApproveAction => "approve_action",
        hull_core::DecisionQuestionKind::ResolveBlock => "resolve_block",
    };
    transaction.execute(
        "INSERT INTO decisions(project_id,decision_id,requester_seat_id,source_run_id,source_attempt,source_message_id,source_call_id,urgency,created_at,current_holder_json,state,revision,mission_id,slice_id,origin_task_id,route_json,current_hop,blocked_json,question_kind,question,response_options_json,evidence_json,proposal_json,review_links_json,blocker_task_id,blocker_owner_id,away_triage_json,ambiguous_triage_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28)",
        params![
            request.scope.project().map(|project| project.to_string()),
            request.id.to_string(),
            request.origin.requester.to_string(),
            source_run,
            source_attempt,
            source_message,
            source_call,
            urgency,
            request.created_at.to_string(),
            holder,
            state,
            i64::try_from(request.revision.get()).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
            mission.map(|id| id.to_string()),
            slice.map(|id| id.to_string()),
            request.origin.task.map(|id| id.to_string()),
            serde_json::to_string(&request.route)?,
            request.current_hop,
            serde_json::to_string(&request.blocked)?,
            question_kind,
            request.question,
            serde_json::to_string(&request.response_options)?,
            serde_json::to_string(&request.evidence)?,
            request.proposal.as_ref().map(serde_json::to_string).transpose()?,
            serde_json::to_string(&request.review_links)?,
            snapshot.blocker_pin.map(|pin| pin.task.to_string()),
            snapshot.blocker_pin.map(|pin| pin.owner.to_string()),
            snapshot.away_triage.as_ref().map(serde_json::to_string).transpose()?,
            serde_json::to_string(&snapshot.ambiguous_triage_messages)?,
        ],
    )?;
    Ok(())
}

fn json_column<T: serde::de::DeserializeOwned>(row: &Row<'_>, name: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_str(&row.get::<_, String>(name)?)?)
}

fn decision_scope(row: &Row<'_>) -> Result<DecisionScope, StoreError> {
    let project: Option<String> = row.get("project_id")?;
    let mission: Option<String> = row.get("mission_id")?;
    let slice: Option<String> = row.get("slice_id")?;
    match project {
        None if mission.is_none() && slice.is_none() => Ok(DecisionScope::Host),
        Some(project) => Ok(DecisionScope::Project(
            hull_core::Scope::new(
                crate::parse_id(&project)?,
                mission.as_deref().map(crate::parse_id).transpose()?,
                slice.as_deref().map(crate::parse_id).transpose()?,
            )
            .map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?,
        )),
        None => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}

fn decision_source(row: &Row<'_>) -> Result<Option<DecisionSource>, StoreError> {
    let run: Option<String> = row.get("source_run_id")?;
    let attempt: Option<u32> = row.get("source_attempt")?;
    let message: Option<String> = row.get("source_message_id")?;
    let call: Option<String> = row.get("source_call_id")?;
    match (run, attempt, message, call) {
        (None, None, None, None) => Ok(None),
        (Some(run), Some(attempt), message, call) => {
            let run = crate::parse_id(&run)?;
            let attempt = AttemptId::from_number(attempt).ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?;
            match (message, call) {
                (None, None) => Ok(Some(DecisionSource::Run { run, attempt })),
                (Some(message), Some(call)) => Ok(Some(DecisionSource::ToolCall {
                    run,
                    attempt,
                    assistant_message: crate::parse_id(&message)?,
                    call: crate::parse_id(&call)?,
                })),
                _ => Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                )),
            }
        }
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}

pub(crate) fn read_decision_snapshot(row: &Row<'_>) -> Result<DecisionSnapshot, StoreError> {
    let revision: i64 = row.get("revision")?;
    let revision = hull_core::DecisionRevision::new(
        u64::try_from(revision)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
    )
    .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    let state = match row.get::<_, String>("state")?.as_str() {
        "open" => DecisionState::Open,
        "answered" => DecisionState::Answered,
        "cancelled" => DecisionState::Cancelled,
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    let urgency = match row.get::<_, String>("urgency")?.as_str() {
        "urgent" => DecisionUrgency::Urgent,
        "normal" => DecisionUrgency::Normal,
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    let question_kind = match row.get::<_, String>("question_kind")?.as_str() {
        "choose" => hull_core::DecisionQuestionKind::Choose,
        "approve_action" => hull_core::DecisionQuestionKind::ApproveAction,
        "resolve_block" => hull_core::DecisionQuestionKind::ResolveBlock,
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    let task: Option<String> = row.get("origin_task_id")?;
    let blocker_task: Option<String> = row.get("blocker_task_id")?;
    let blocker_owner: Option<String> = row.get("blocker_owner_id")?;
    let blocker_pin = match (blocker_task, blocker_owner) {
        (None, None) => None,
        (Some(task), Some(owner)) => Some(DecisionBlockerPin {
            task: crate::parse_id(&task)?,
            owner: crate::parse_id(&owner)?,
        }),
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    let proposal: Option<String> = row.get("proposal_json")?;
    let away: Option<String> = row.get("away_triage_json")?;
    Ok(DecisionSnapshot {
        request: DecisionRequest {
            id: crate::parse_id(&row.get::<_, String>("decision_id")?)?,
            revision,
            scope: decision_scope(row)?,
            created_at: crate::parse_timestamp(&row.get::<_, String>("created_at")?)?,
            origin: hull_core::DecisionOrigin {
                task: task.as_deref().map(crate::parse_id).transpose()?,
                requester: crate::parse_id(&row.get::<_, String>("requester_seat_id")?)?,
            },
            route: json_column(row, "route_json")?,
            current_hop: row.get("current_hop")?,
            state,
            urgency,
            blocked: json_column(row, "blocked_json")?,
            question_kind,
            question: row.get("question")?,
            response_options: json_column(row, "response_options_json")?,
            evidence: json_column(row, "evidence_json")?,
            proposal: proposal
                .map(|json| serde_json::from_str(&json))
                .transpose()?,
            review_links: json_column(row, "review_links_json")?,
        },
        blocker_pin,
        source: decision_source(row)?,
        away_triage: away.map(|json| serde_json::from_str(&json)).transpose()?,
        ambiguous_triage_messages: json_column(row, "ambiguous_triage_json")?,
    })
}

fn load_decision_record(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    decision: DecisionId,
) -> Result<DecisionRecord, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT d.*,w.stop_reason FROM decisions d LEFT JOIN wake_intents w ON w.decision_id=d.decision_id WHERE d.project_id IS ?1 AND d.decision_id=?2",
    )?;
    let mut rows = statement.query(params![
        project.map(|id| id.to_string()),
        decision.to_string()
    ])?;
    let row = rows
        .next()?
        .ok_or(StoreError::Decision(crate::DecisionErrorKind::NotFound))?;
    let answer: Option<String> = row.get("answer_command_json")?;
    let overrides: String = row.get("override_reasons_json")?;
    let continuation_stop: Option<String> = row.get("stop_reason")?;
    let record = DecisionRecord {
        snapshot: read_decision_snapshot(row)?,
        answer: answer
            .map(|json| {
                serde_json::from_str::<AnswerDecisionInput>(&json).map(|input| input.answer)
            })
            .transpose()?,
        overrides: serde_json::from_str(&overrides)?,
        continuation_stop: continuation_stop
            .as_deref()
            .map(crate::parse_wake_stop_reason)
            .transpose()?,
    };
    // The caller already verified the authorized project set in this transaction.
    if let DecisionScope::Project(scope) = record.snapshot.request.scope {
        crate::work_validation::validate_scope_mission_and_slice(transaction, &scope)?;
    }
    Ok(record)
}

pub(crate) fn latest_decision(
    transaction: &Transaction<'_>,
    decision: DecisionId,
) -> Result<DecisionSnapshot, StoreError> {
    let mut statement = transaction.prepare("SELECT * FROM decisions WHERE decision_id=?1")?;
    let mut rows = statement.query([decision.to_string()])?;
    let row = rows
        .next()?
        .ok_or(StoreError::Decision(crate::DecisionErrorKind::NotFound))?;
    read_decision_snapshot(row)
}

fn validate_page_limit(limit: usize) -> Result<(), StoreError> {
    if limit == 0 || limit > MAX_DECISION_PAGE {
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
    } else {
        Ok(())
    }
}
