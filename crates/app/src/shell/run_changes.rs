use super::*;

impl AppShell {
    pub(super) fn start_run_change_consumer(
        &mut self,
        data: crate::runtime_data::RuntimeHostData,
        cx: &mut Context<Self>,
    ) {
        let mut changes = data.subscribe_run_changes();
        self.run_change_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let change = match changes.recv().await {
                    Ok(change) => Some(change),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if this
                    .update(cx, |shell, cx| shell.refresh_run_change(change, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn refresh_run_change(
        &mut self,
        change: Option<hull_runtime::RunChange>,
        cx: &mut Context<Self>,
    ) {
        if let (Some(target), Some(view)) = (self.seat_view_target, &self.seat_view)
            && change.is_none_or(|change| {
                change.project == target.project && change.owner == target.seat
            })
        {
            view.update(cx, |view, cx| {
                view.refresh_transcript_for(target, cx);
                view.refresh_run_state(cx);
                if let Some(change) = change
                    && let Some(state) = change.state
                {
                    view.apply_run_transition(target, change.run, state, cx);
                }
            });
        }
        if let Some(project) = self.runtime_data.as_ref().map(RuntimeProjectData::project)
            && change.is_none_or(|change| change.project == Some(project))
        {
            self.request_project_home_load(cx);
            self.refresh_selected_mission_usage(cx);
            if let Some(view) = &self.routines_view {
                view.update(cx, |view, cx| {
                    view.refresh_after_run_terminal_event(project, cx)
                });
            }
        }
    }
}
