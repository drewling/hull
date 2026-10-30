use super::{AppDestination, AppShell, Context, ProjectId};

impl AppShell {
    pub(super) fn switch_project(
        &mut self,
        project: ProjectId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let same_project = self
            .runtime_data
            .as_ref()
            .is_some_and(|data| data.project() == project);
        if same_project && self.destination == AppDestination::ProjectHome {
            return;
        }
        if !same_project {
            let Some(data) = self.host_runtime_data() else {
                return;
            };
            self.runtime_data = Some(data.for_project(project, name));
        }
        self.reset_project_event_consumer();
        self.set_destination(AppDestination::ProjectHome, cx);
        self.selected_index = None;
        self.started_seat_to_select = None;
        self.seat_view_target = None;
        // Keep the saved project readable while explicit entry opens its agent context.
        // Only entry activates. Ordinary home refreshes remain read-only.
        self.request_project_home_load(cx);
        self.request_project_load(cx);
        cx.notify();
    }
}
