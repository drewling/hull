use gpui::{Context, Task};

use crate::{
    decisions::InboxCountState,
    runtime_data::{InboxQuery, RuntimeHostData},
    sidebar::load_consistent_project_window,
};

pub(crate) struct WorkspaceInboxCount {
    pub(crate) state: InboxCountState,
    task: Option<Task<()>>,
}

impl Default for WorkspaceInboxCount {
    fn default() -> Self {
        Self {
            state: InboxCountState::Loading,
            task: None,
        }
    }
}

impl WorkspaceInboxCount {
    pub(crate) fn fail(&mut self, cx: &mut Context<Self>) {
        drop(self.task.take());
        self.state = InboxCountState::Failed;
        cx.notify();
    }

    pub(crate) fn refresh(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        drop(self.task.take());
        // Keep the last count on screen while it rereads, so the row does not blink.
        if !matches!(self.state, InboxCountState::Ready(_)) {
            self.state = InboxCountState::Loading;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let count = match load_consistent_project_window(&data, None).await {
                Ok(window) => data
                    .load_inbox_count(InboxQuery {
                        projects: window.projects.iter().map(|project| project.id).collect(),
                        include_host: true,
                    })
                    .await
                    .ok(),
                Err(_) => None,
            };
            // The workspace may have closed while the read was in flight.
            this.update(cx, |this, cx| {
                this.state = count.map_or(InboxCountState::Failed, InboxCountState::Ready);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}
