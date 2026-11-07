#[allow(clippy::wildcard_imports)]
use super::*;

impl Runtime {
    pub(crate) async fn run_terminal_state(
        &self,
        project: ProjectId,
        run: RunId,
        mut cursor: EventCursor,
    ) -> Result<Option<RunState>, RuntimeError> {
        let mut state = None;
        loop {
            let page = self
                .store_call(move |store| store.events_after(project, cursor, 1_000))
                .await?;
            if page.events.is_empty() || page.next_cursor <= cursor {
                return Ok(state);
            }
            for envelope in page.events {
                if let hull_core::DomainEvent::RunTransitioned {
                    run: event_run,
                    state: event_state,
                } = envelope.event
                    && event_run == run
                {
                    state = Some(event_state);
                }
            }
            cursor = page.next_cursor;
        }
    }

    pub(crate) async fn attempt_terminal_state(
        &self,
        project: ProjectId,
        attempt: AttemptId,
        mut cursor: EventCursor,
    ) -> Result<Option<AttemptState>, RuntimeError> {
        let mut state = None;
        loop {
            let page = self
                .store_call(move |store| store.events_after(project, cursor, 1_000))
                .await?;
            if page.events.is_empty() || page.next_cursor <= cursor {
                return Ok(state);
            }
            for envelope in page.events {
                if let hull_core::DomainEvent::AttemptTransitioned {
                    attempt: event_attempt,
                    state: event_state,
                    ..
                } = envelope.event
                    && event_attempt == attempt
                {
                    state = Some(event_state);
                }
            }
            cursor = page.next_cursor;
        }
    }
}
