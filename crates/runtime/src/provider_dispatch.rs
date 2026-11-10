use crate::{Runtime, RuntimeError};
use hull_core::{Message, ProjectId, SeatId};

#[derive(Clone)]
pub(super) enum ProviderDispatchContext {
    Store {
        project: Option<ProjectId>,
        owner: SeatId,
    },
}

pub(super) async fn prepare_dispatch(
    runtime: &Runtime,
    messages: Vec<Message>,
    context: &ProviderDispatchContext,
    include_plan: bool,
) -> Result<Vec<Message>, RuntimeError> {
    let ProviderDispatchContext::Store { project, owner } = context;

    let nudge = if let (true, Some(project)) = (include_plan, project) {
        runtime
            .unfinished_todo_nudge(*project, *owner)
            .await
            .map_err(|error| RuntimeError::SavedPlanRefreshFailed(Box::new(error)))?
    } else {
        None
    };
    let mut messages = messages;
    if include_plan {
        if let Some(nudge) = nudge {
            messages.retain(|message| !crate::todo_nudge::is_saved_plan_nudge(message));
            messages.push(nudge);
        }
    } else {
        messages.retain(|message| !crate::todo_nudge::is_saved_plan_nudge(message));
    }

    Ok(messages)
}
