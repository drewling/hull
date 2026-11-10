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
    use super::*;
    use hull_core::{CommandId, QueueItemId, Scope, SeatId, TaskId};
    use hull_runtime::{Runtime, ShutdownMode, Store};
    use std::{path::Path, time::Duration};
    use tempfile::TempDir;

    fn create_task(store: &Store, project: ProjectId, seat: SeatId) {
        store
            .create_task(
                CommandId::new(),
                project,
                TaskId::new(),
                "Project event validation",
                QueueItemId::new(),
                seat,
            )
            .expect("task creates");
    }

    fn open_runtime(store: Store, root: &Path) -> Runtime {
        Runtime::new(store, root.join("artifacts"), Vec::new(), Vec::new()).expect("Runtime opens")
    }

    #[tokio::test]
    async fn project_event_pages_reject_incomplete_or_foreign_data_but_allow_global_cursor_gaps() {
        let root = TempDir::new().expect("temporary directory");
        let store = Store::open(root.path().join("store.sqlite")).expect("Store opens");
        let project = ProjectId::new();
        let foreign_project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(
                CommandId::new(),
                project,
                "Events",
                std::path::Path::new("/project"),
            )
            .expect("project creates");
        store
            .create_project(
                CommandId::new(),
                foreign_project,
                "Other events",
                std::path::Path::new("/project"),
            )
            .expect("foreign project creates");
        store
            .create_seat(CommandId::new(), project, seat, "Builder", "builder")
            .expect("seat creates");
        let after = store.snapshot(project).expect("initial snapshot").cursor;
        create_task(&store, project, seat);
        create_task(&store, project, seat);

        let runtime = open_runtime(store, root.path());
        let mut subscription = runtime
            .subscribe_project_events(project, after)
            .expect("subscription starts");
        let page = tokio::time::timeout(Duration::from_secs(2), subscription.next_page())
            .await
            .expect("events arrive")
            .expect("page reads");
        assert!(page.events.len() >= 2);
        assert!(valid_project_event_page(&page, project, after));

        let mut empty = page.clone();
        empty.events.clear();
        assert!(!valid_project_event_page(&empty, project, after));

        let mut foreign = page.clone();
        foreign.events[0].scope = Scope::new(foreign_project, None, None)
            .expect("project scope creates")
            .into();
        assert!(!valid_project_event_page(&foreign, project, after));

        let mut unordered = page.clone();
        unordered.events.swap(0, 1);
        assert!(!valid_project_event_page(&unordered, project, after));

        let mut incomplete = page.clone();
        incomplete.next_cursor = EventCursor::new(page.next_cursor.get() + 1);
        assert!(!valid_project_event_page(&incomplete, project, after));

        let mut with_global_journal_gaps = page.clone();
        for (index, event) in with_global_journal_gaps.events.iter_mut().enumerate() {
            event.cursor = EventCursor::new(after.get() + (index as u64 + 1) * 2);
        }
        with_global_journal_gaps.next_cursor = with_global_journal_gaps
            .events
            .last()
            .expect("event page is non-empty")
            .cursor;
        assert!(valid_project_event_page(
            &with_global_journal_gaps,
            project,
            after
        ));

        runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .expect("Runtime shuts down");
    }
}
