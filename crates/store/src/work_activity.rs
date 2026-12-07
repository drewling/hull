use hull_core::{Actor, TaskId, Timestamp};
use rusqlite::{Transaction, params};

use crate::StoreError;

#[derive(Clone, Copy)]
pub(super) enum WorkActivity {
    Blocked,
    Unblocked,
    Completed,
    Cancelled,
}

pub(super) fn append_work_activity(
    transaction: &Transaction<'_>,
    task: TaskId,
    actor: Actor,
    activity: WorkActivity,
) -> Result<(), StoreError> {
    let (kind, reason_column) = match activity {
        WorkActivity::Blocked => ("work_blocked", Some("blocked_reason")),
        WorkActivity::Unblocked => ("work_unblocked", None),
        WorkActivity::Completed => ("work_completed", None),
        WorkActivity::Cancelled => ("work_cancelled", Some("cancellation_reason")),
    };
    let (reason, truncated) = match reason_column {
        Some(column) => {
            let reason: Option<String> = transaction.query_row(
                &format!("SELECT {column} FROM tasks WHERE id=?1"),
                [task.to_string()],
                |row| row.get(0),
            )?;
            let (preview, truncated) = crate::briefing::blocker_preview(reason.as_deref().ok_or(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            )?);
            (Some(preview), truncated)
        }
        None => (None, false),
    };
    let seat = match actor {
        Actor::Seat(seat) => Some(seat.to_string()),
        Actor::User | Actor::System => None,
    };
    let summary = serde_json::json!({ "reason": reason, "truncated": truncated }).to_string();
    transaction.execute(
        "INSERT INTO activity(at,project_id,seat_id,kind,ref_id,summary_json) SELECT ?2,project_id,?3,?4,id,?5 FROM tasks WHERE id=?1",
        params![task.to_string(), crate::timestamp_text(Timestamp::now()), seat, kind, summary],
    )?;
    Ok(())
}
