use super::{EventCursor, ProjectLoadError, RuntimeProjectData};
use hull_runtime::ProjectEventSubscription;

impl RuntimeProjectData {
    pub(crate) fn subscribe_project_events(
        &self,
        cursor: EventCursor,
    ) -> Result<ProjectEventSubscription, ProjectLoadError> {
        #[cfg(test)]
        if let Some(observer) = self
            .event_subscribed_cursor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _test_result = observer.send(cursor);
        }
        let _guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        self.runtime
            .subscribe_project_events(self.project, cursor)
            .map_err(ProjectLoadError::from)
    }

    pub(crate) async fn next_project_event_page(
        &self,
        mut subscription: ProjectEventSubscription,
    ) -> Result<(ProjectEventSubscription, hull_runtime::EventPage), ProjectLoadError> {
        #[cfg(test)]
        let fail_next_page = self.fail_next_event_page.clone();
        #[cfg(test)]
        let wait_started = self.event_page_wait_started.clone();
        self.run_on_executor(async move {
            #[cfg(test)]
            if fail_next_page.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(ProjectLoadError::Busy);
            }
            let page = {
                let page_future = subscription.next_page();
                tokio::pin!(page_future);
                #[cfg(test)]
                let mut wait_signal = wait_started
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                std::future::poll_fn(|cx| {
                    let result = page_future.as_mut().poll(cx);
                    #[cfg(test)]
                    if result.is_pending()
                        && let Some(sender) = wait_signal.take()
                    {
                        let _test_result = sender.send(());
                    }
                    result
                })
                .await
                .map_err(ProjectLoadError::from)?
            };
            Ok((subscription, page))
        })
        .await
    }
}
