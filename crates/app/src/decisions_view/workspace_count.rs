use gpui::{Context, Task};
use hull_core::{CommandId, DecisionId, ProjectId};
use hull_runtime::DecisionInboxFilter;
use std::collections::HashSet;

use crate::{
    decisions::InboxCountState,
    runtime_data::{InboxQuery, RuntimeHostData},
    sidebar::load_consistent_project_window,
};

pub(crate) struct WorkspaceInboxCount {
    pub(crate) state: InboxCountState,
    pub(crate) decisions: Option<HashSet<(Option<ProjectId>, DecisionId)>>,
    task: Option<Task<()>>,
    refresh_pending: bool,
}

impl Default for WorkspaceInboxCount {
    fn default() -> Self {
        Self {
            state: InboxCountState::Loading,
            decisions: None,
            task: None,
            refresh_pending: false,
        }
    }
}

impl WorkspaceInboxCount {
    pub(crate) fn fail(&mut self, cx: &mut Context<Self>) {
        drop(self.task.take());
        self.refresh_pending = false;
        if self.decisions.is_none() {
            self.state = InboxCountState::Failed;
        }
        cx.notify();
    }

    pub(crate) fn refresh(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.refresh_pending = true;
            return;
        }
        // Keep the last count on screen while it rereads, so the row does not blink.
        if !matches!(self.state, InboxCountState::Ready(_)) {
            self.state = InboxCountState::Loading;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let decisions = match load_consistent_project_window(&data, None).await {
                Ok(window) => {
                    let mut after = None;
                    let mut decisions = HashSet::new();
                    loop {
                        let page = data
                            .load_inbox(
                                CommandId::new(),
                                InboxQuery {
                                    projects: window
                                        .projects
                                        .iter()
                                        .map(|project| project.id)
                                        .collect(),
                                    include_host: true,
                                },
                                DecisionInboxFilter::WaitingOnYou,
                                after,
                            )
                            .await
                            .result;
                        let Ok(page) = page else {
                            break None;
                        };
                        decisions.extend(page.decisions.into_iter().map(|snapshot| {
                            (snapshot.request.scope.project(), snapshot.request.id)
                        }));
                        after = page.next_after_id;
                        if after.is_none() {
                            break Some(decisions);
                        }
                    }
                }
                Err(_) => None,
            };
            // The workspace may have closed while the read was in flight.
            this.update(cx, |this, cx| {
                this.task = None;
                if let Some(decisions) = decisions {
                    this.state = InboxCountState::Ready(decisions.len());
                    this.decisions = Some(decisions);
                } else if this.decisions.is_none() {
                    this.state = InboxCountState::Failed;
                }
                if std::mem::take(&mut this.refresh_pending) {
                    this.refresh(data, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}
