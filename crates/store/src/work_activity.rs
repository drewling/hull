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
    let (kind, reason, truncated) = match activity {
        WorkActivity::Blocked => {
            let reason: Option<String> = transaction.query_row(
                "SELECT blocked_reason FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )?;
            let (preview, truncated) = crate::briefing::blocker_preview(
                reason.as_deref().ok_or(StoreError::MalformedRecord)?,
            );
            ("work_blocked", Some(preview), truncated)
        }
        WorkActivity::Unblocked => ("work_unblocked", None, false),
        WorkActivity::Completed => ("work_completed", None, false),
        WorkActivity::Cancelled => ("work_cancelled", None, false),
    };
    let seat = match actor {
        Actor::Seat(seat) => Some(seat.to_string()),
        Actor::User | Actor::System => None,
    };
    let summary = serde_json::json!({ "reason": reason, "truncated": truncated }).to_string();
    let changed = transaction.execute(
        "INSERT INTO activity(at,project_id,seat_id,kind,ref_id,summary_json) SELECT ?2,project_id,?3,?4,id,?5 FROM tasks WHERE id=?1",
        params![task.to_string(), crate::timestamp_text(Timestamp::now()), seat, kind, summary],
    )?;
    if changed != 1 {
        return Err(StoreError::TaskNotFound);
    }
    Ok(())
}
