use crate::{ProjectId, SeatId, TodoItemId};
use serde::{Deserialize, Serialize};

const MAX_TODO_ITEMS: usize = 100;
const MAX_TODO_TITLE_CHARS: usize = 256;
const MAX_BLOCKED_REASON_CHARS: usize = 1_024;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// Validated persisted todo projection for one stable project and seat identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoPlan {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub items: Vec<TodoItem>,
}

/// A replacement request before Store assigns the next revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TodoPlanContent {
    pub items: Vec<TodoItem>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TodoPlanError {
    #[error("todo plan contains more than 100 items")]
    TooManyItems,
    #[error("todo item IDs must be unique")]
    DuplicateItemId,
    #[error("todo item title must be non-empty and at most 256 characters")]
    InvalidTitle,
    #[error("todo blocker reason must be non-empty and at most 1024 characters")]
    InvalidBlockedReason,
    #[error("only the in-progress todo item may have a blocked reason")]
    UnexpectedBlockedReason,
    #[error("an unfinished todo plan must have exactly one in-progress item")]
    InvalidActiveItemCount,
}

impl TodoPlanContent {
    /// Validates the whole replacement before it can be persisted.
    ///
    /// # Errors
    ///
    /// Returns a [`TodoPlanError`] if item data or the active-item invariant is invalid.
    pub fn validate(&self) -> Result<(), TodoPlanError> {
        if self.items.len() > MAX_TODO_ITEMS {
            return Err(TodoPlanError::TooManyItems);
        }

        let mut ids = std::collections::HashSet::with_capacity(self.items.len());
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
            return Err(TodoPlanError::InvalidActiveItemCount);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{TodoItem, TodoPlanContent, TodoPlanError, TodoStatus};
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
        for items in [
            vec![item(TodoStatus::Pending)],
            vec![item(TodoStatus::InProgress), item(TodoStatus::InProgress)],
        ] {
            assert_eq!(
                TodoPlanContent { items }.validate(),
                Err(TodoPlanError::InvalidActiveItemCount)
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
}
