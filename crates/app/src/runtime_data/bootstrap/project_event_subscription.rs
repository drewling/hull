use super::{EventCursor, ProjectLoadError, RuntimeProjectData};
use hull_runtime::ProjectEventSubscription;
#[cfg(test)]
use std::sync::mpsc;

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
            let _ = observer.send(cursor);
        }
        let _guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        self.runtime
            .subscribe_project_events(self.project, cursor)
            .map_err(ProjectLoadError::from)
    }

    #[cfg(test)]
    pub(crate) fn signal_event_page_wait_for_test(&mut self, sender: mpsc::Sender<()>) {
        *self
            .event_page_wait_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    #[cfg(test)]
    pub(crate) fn observe_event_subscriptions_for_test(
        &self,
        sender: tokio::sync::mpsc::UnboundedSender<EventCursor>,
    ) {
        *self
            .event_subscribed_cursor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    #[cfg(test)]
    pub(crate) fn fail_next_event_page_for_test(&self) {
        self.fail_next_event_page
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) async fn wait_event_projection_barrier_for_test(&self) {
        let barrier = self
            .event_projection_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((started, release)) = barrier {
            let _ = started.send(());
            release.notified().await;
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_event_apply_for_test(
        &self,
        sender: tokio::sync::mpsc::UnboundedSender<bool>,
    ) {
        *self
            .event_apply_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    #[cfg(test)]
    pub(crate) fn report_event_apply_for_test(&self, applied: bool) {
        if let Some(observer) = self
            .event_apply_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _ = observer.send(applied);
        }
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
                        let _ = sender.send(());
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
