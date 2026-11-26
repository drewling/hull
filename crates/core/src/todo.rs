use crate::{AttemptId, ProjectId, RunId, SeatId, TodoItemId};
use serde::{Deserialize, Serialize};

const MAX_TODO_TITLE_CHARS: usize = 256;
const MAX_BLOCKED_REASON_CHARS: usize = 1_024;
pub const MAX_TODO_PLAN_SERIALIZED_BYTES: usize = 1_000_000;
pub const TODO_PLAN_PAGE_SIZE: usize = 8;

/// Lifecycle state for one item in a seat's durable work plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

/// One stable, user-visible item in a seat's todo plan.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: TodoItemId,
    pub title: String,
    pub status: TodoStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// Validated persisted todo projection for one stable seat and its optional project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoPlan {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub revision: u64,
    pub items: Vec<TodoItem>,
}

/// A revision-bound checkpoint for reading one seat's todo plan.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoPlanCursor {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub revision: u64,
    pub offset: u64,
}

/// One bounded page from a durable todo plan.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoPlanPage {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub revision: u64,
    pub offset: u64,
    pub items: Vec<TodoItem>,
    pub total_items: u64,
    pub next_cursor: Option<TodoPlanCursor>,
}

/// A seat-authored replacement for its durable plan.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplaceSeatTodoPlanInput {
    pub seat: SeatId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
    pub expected_revision: u64,
    pub content: TodoPlanContent,
}

/// A replacement request before Store assigns the next revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoPlanContent {
    pub items: Vec<TodoItem>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TodoPlanError {
    #[error("todo plan exceeds the saved-plan byte limit")]
    SerializedPlanTooLarge,
    #[error("todo item serialization failed")]
    SerializationFailed,
    #[error("todo item IDs must be unique")]
    DuplicateItemId,
    #[error("todo item title must be non-empty and at most 256 characters")]
    InvalidTitle,
    #[error("todo blocker reason must be non-empty and at most 1024 characters")]
    InvalidBlockedReason,
    #[error("only the in-progress todo item may have a blocked reason")]
    UnexpectedBlockedReason,
    #[error("an unfinished todo plan must have exactly one item in_progress, found {found}")]
    InvalidActiveItemCount { found: usize },
}

impl TodoPlanContent {
    /// Checks the serialized size before persistence or command hashing.
    ///
    /// # Errors
    ///
    /// Returns a [`TodoPlanError`] if a string exceeds its maximum representable byte length,
    /// serialization fails, or the complete plan exceeds the saved-plan byte limit.
    pub fn validate_serialized_size(&self) -> Result<(), TodoPlanError> {
        let mut serialized_bytes = 2usize;
        for (index, item) in self.items.iter().enumerate() {
            if item.title.len() > MAX_TODO_TITLE_CHARS.saturating_mul(4) {
                return Err(TodoPlanError::InvalidTitle);
            }
            if item
                .blocked_reason
                .as_ref()
                .is_some_and(|reason| reason.len() > MAX_BLOCKED_REASON_CHARS.saturating_mul(4))
            {
                return Err(TodoPlanError::InvalidBlockedReason);
            }
            let item_bytes = serde_json::to_vec(item)
                .map_err(|_| TodoPlanError::SerializationFailed)?
                .len();
            serialized_bytes = serialized_bytes
                .saturating_add(item_bytes)
                .saturating_add(usize::from(index > 0));
            if serialized_bytes > MAX_TODO_PLAN_SERIALIZED_BYTES {
                return Err(TodoPlanError::SerializedPlanTooLarge);
            }
        }
        Ok(())
    }

    /// Validates the whole replacement before it can be persisted.
    ///
    /// # Errors
    ///
    /// Returns a [`TodoPlanError`] if item data or the active-item invariant is invalid.
    pub fn validate(&self) -> Result<(), TodoPlanError> {
        self.validate_serialized_size()?;
        let mut ids = std::collections::HashSet::new();
        let mut active_count = 0;
        let mut unfinished = false;
        for item in &self.items {
            if !ids.insert(item.id) {
                return Err(TodoPlanError::DuplicateItemId);
            }
            let title_len = item.title.trim().chars().count();
            if title_len == 0 || title_len > MAX_TODO_TITLE_CHARS {
                return Err(TodoPlanError::InvalidTitle);
            }
            match (&item.status, &item.blocked_reason) {
                (TodoStatus::InProgress, Some(reason))
                    if !reason.trim().is_empty()
                        && reason.trim().chars().count() <= MAX_BLOCKED_REASON_CHARS => {}
                (_, Some(reason))
                    if reason.trim().is_empty()
                        || reason.trim().chars().count() > MAX_BLOCKED_REASON_CHARS =>
                {
                    return Err(TodoPlanError::InvalidBlockedReason);
                }
                (TodoStatus::InProgress, _) => {}
                (_, Some(_)) => return Err(TodoPlanError::UnexpectedBlockedReason),
                _ => {}
            }
            if item.status == TodoStatus::InProgress {
                active_count += 1;
            }
            if matches!(item.status, TodoStatus::Pending | TodoStatus::InProgress) {
                unfinished = true;
            }
        }

        if active_count != usize::from(unfinished) {
            return Err(TodoPlanError::InvalidActiveItemCount {
                found: active_count,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_TODO_PLAN_SERIALIZED_BYTES, TodoItem, TodoPlanContent, TodoPlanError, TodoStatus,
    };
    use crate::TodoItemId;

    fn item(status: TodoStatus) -> TodoItem {
        TodoItem {
            id: TodoItemId::new(),
            title: "Finish the implementation".to_owned(),
            status,
            blocked_reason: None,
        }
    }

    #[test]
    fn unfinished_plan_requires_exactly_one_in_progress_item() {
        for (items, found) in [
            (vec![item(TodoStatus::Pending)], 0),
            (
                vec![item(TodoStatus::InProgress), item(TodoStatus::InProgress)],
                2,
            ),
        ] {
            assert_eq!(
                TodoPlanContent { items }.validate(),
                Err(TodoPlanError::InvalidActiveItemCount { found })
            );
        }

        assert!(
            TodoPlanContent {
                items: vec![item(TodoStatus::InProgress), item(TodoStatus::Pending)]
            }
            .validate()
            .is_ok()
        );
        assert!(
            TodoPlanContent {
                items: vec![item(TodoStatus::Completed), item(TodoStatus::Cancelled)]
            }
            .validate()
            .is_ok()
        );
        let mut cancelled_with_reason = item(TodoStatus::Cancelled);
        cancelled_with_reason.blocked_reason = Some("Waiting for input".to_owned());
        assert_eq!(
            TodoPlanContent {
                items: vec![item(TodoStatus::InProgress), cancelled_with_reason]
            }
            .validate(),
            Err(TodoPlanError::UnexpectedBlockedReason)
        );
        let mut blocked_active = item(TodoStatus::InProgress);
        blocked_active.blocked_reason = Some("Waiting for input".to_owned());
        assert!(
            TodoPlanContent {
                items: vec![blocked_active]
            }
            .validate()
            .is_ok()
        );
        assert!(TodoPlanContent { items: Vec::new() }.validate().is_ok());
        assert!(
            TodoPlanContent {
                items: vec![item(TodoStatus::Completed)]
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn saved_plan_accepts_more_than_one_hundred_items() {
        let mut items = vec![item(TodoStatus::InProgress)];
        items.extend((0..100).map(|_| item(TodoStatus::Pending)));

        assert!(TodoPlanContent { items }.validate().is_ok());
    }

    #[test]
    fn saved_plan_rejects_serialized_payloads_over_the_event_safety_bound() {
        let mut items = vec![item(TodoStatus::InProgress)];
        items.extend((0..12_000).map(|_| item(TodoStatus::Pending)));

        assert!(serde_json::to_vec(&items).unwrap().len() > MAX_TODO_PLAN_SERIALIZED_BYTES);
        assert_eq!(
            TodoPlanContent { items }.validate(),
            Err(TodoPlanError::SerializedPlanTooLarge)
        );
    }
}
