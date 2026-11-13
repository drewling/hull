use hull_core::{
    Actor, AttemptId, DecisionAnswer, DecisionBlockerPin, DecisionId, DecisionRequest,
    DecisionRevision, DecisionScope, DecisionSnapshot, DecisionSource, DecisionState,
    DecisionUrgency, ProjectId, RunId, SeatId, TaskId, WakeId,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::StoreError;

mod create;

const MAX_PROJECT_CONTEXT: usize = 10_000;
const MAX_DECISION_PAGE: usize = 100;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateDecisionInput {
    pub command_id: hull_core::CommandId,
    pub actor: Actor,
    pub owner: SeatId,
    pub request: DecisionRequest,
}

/// Creates a decision from the exact active run attempt that asked the user.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateDecisionForRunInput {
    pub command_id: hull_core::CommandId,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdvanceDecisionRouteInput {
    pub command_id: hull_core::CommandId,
    pub decision: DecisionId,
    pub expected_revision: DecisionRevision,
    pub actor: Actor,
    pub owner: Option<SeatId>,
    pub user_override_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnswerDecisionInput {
    pub answer: DecisionAnswer,
    pub owner: Option<SeatId>,
    pub continuation_wake: Option<WakeId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionInboxFilter {
    WaitingOnYou,
    InProgressElsewhere,
    Answered,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionInboxPage {
    pub decisions: Vec<DecisionSnapshot>,
    pub next_after_id: Option<DecisionId>,
}

/// Authorization and target scope for one decision read.
#[derive(Clone, Copy)]
pub struct DecisionReadScope<'a> {
    actor: Actor,
    authorized_projects: &'a [ProjectId],
    include_host: bool,
    project: Option<ProjectId>,
}

impl<'a> DecisionReadScope<'a> {
    /// Creates a decision read scope from the caller's authorized projects and target.
    #[must_use]
    pub const fn new(
        actor: Actor,
        authorized_projects: &'a [ProjectId],
        include_host: bool,
        project: Option<ProjectId>,
    ) -> Self {
        Self {
            actor,
            authorized_projects,
            include_host,
            project,
        }
    }
}

pub use hull_core::{DecisionHistoryPage, DecisionRecord};

mod commands;
mod queries;

fn canonical_projects(
    projects: &[ProjectId],
    include_host: bool,
    actor: Actor,
) -> Result<Vec<ProjectId>, StoreError> {
    if include_host && actor != Actor::User {
        return Err(StoreError::DecisionNotAuthorized);
    }
    if (projects.is_empty() && !include_host) || projects.len() > MAX_PROJECT_CONTEXT {
        return Err(StoreError::LimitExceeded);
    }
    let mut canonical = projects.to_vec();
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn validate_read_context(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
) -> Result<(), StoreError> {
    let project_ids = serde_json::to_string(projects)?;
    let found: i64 = transaction.query_row(
        "SELECT COUNT(DISTINCT id) FROM projects WHERE id IN (
            SELECT value FROM json_each(?1)
        )",
        [project_ids],
        |row| row.get(0),
    )?;
    let found = usize::try_from(found)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if found != projects.len() {
        return Err(StoreError::ProjectNotFound);
    }
    Ok(())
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
                Err(StoreError::SeatNotFound)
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
        return Err(StoreError::InvalidDecision);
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
        return Err(StoreError::TaskNotFound);
    };
    if state != "pending"
        || reason
            .as_deref()
            .is_none_or(|reason| reason.trim().is_empty())
    {
        return Err(StoreError::WorkBlocked);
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

fn save_snapshot(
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
    transaction.execute(
        "INSERT INTO decisions(project_id,decision_id,requester_seat_id,source_run_id,source_attempt,source_message_id,source_call_id,urgency,created_at,current_holder_json,state,snapshot_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
         ON CONFLICT(decision_id) DO UPDATE SET
           urgency=excluded.urgency,
           current_holder_json=excluded.current_holder_json, state=excluded.state,
           snapshot_json=excluded.snapshot_json",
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
            serde_json::to_string(snapshot)?,
        ],
    )?;
    Ok(())
}

fn load_decision_record(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    decision: DecisionId,
) -> Result<DecisionRecord, StoreError> {
    let row: Option<(String, Option<String>, String, Option<String>)> = transaction
        .query_row(
            "SELECT d.snapshot_json,d.answer_command_json,d.override_reasons_json,w.stop_reason FROM decisions d LEFT JOIN wake_intents w ON w.decision_id=d.decision_id WHERE d.project_id IS ?1 AND d.decision_id=?2",
            params![project.map(|id| id.to_string()), decision.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((json, answer, overrides, continuation_stop)) = row else {
        return Err(StoreError::DecisionNotFound);
    };
    Ok(DecisionRecord {
        snapshot: serde_json::from_str(&json)?,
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
    })
}

fn latest_decision(
    transaction: &Transaction<'_>,
    decision: DecisionId,
) -> Result<DecisionSnapshot, StoreError> {
    let row: Option<(Option<String>, String)> = transaction
        .query_row(
            "SELECT project_id,snapshot_json FROM decisions WHERE decision_id=?1",
            [decision.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((_project, json)) = row else {
        return Err(StoreError::DecisionNotFound);
    };
    Ok(serde_json::from_str(&json)?)
}

fn validate_pinned_blocker(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
) -> Result<(), StoreError> {
    let pin = snapshot
        .blocker_pin
        .ok_or(StoreError::DecisionBlockerChanged)?;
    let current: Option<(String, String, Option<String>)> = transaction
        .query_row(
            "SELECT owner,state,blocked_reason FROM tasks WHERE id=?1",
            [pin.task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((owner, state, reason)) = current else {
        return Err(StoreError::DecisionBlockerChanged);
    };
    if owner != pin.owner.to_string() || state != "pending" || reason.is_none() {
        return Err(StoreError::DecisionBlockerChanged);
    }
    Ok(())
}

fn validate_page_limit(limit: usize) -> Result<(), StoreError> {
    if limit == 0 || limit > MAX_DECISION_PAGE {
        Err(StoreError::LimitExceeded)
    } else {
        Ok(())
    }
}
