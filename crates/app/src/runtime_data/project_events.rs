use hull_core::{EventCursor, ProjectId};
use hull_runtime::EventPage;

/// Rejects foreign, unordered, or incomplete pages before a project projection can acknowledge
/// them. Project cursors can have gaps because the durable journal also contains other projects.
pub(crate) fn valid_project_event_page(
    page: &EventPage,
    project: ProjectId,
    after: EventCursor,
) -> bool {
    let Some(first) = page.events.first() else {
        return false;
    };
    let Some(last) = page.events.last() else {
        return false;
    };
    first.cursor > after
        && page
            .events
            .iter()
            .all(|event| event.scope.project() == Some(project))
        && page
            .events
            .windows(2)
            .all(|pair| pair[0].cursor < pair[1].cursor)
        && last.cursor == page.next_cursor
}

#[cfg(test)]
mod tests {
    
    
    
    
    






}
