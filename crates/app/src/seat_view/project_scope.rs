use super::SeatView;
use gpui::Context;

const PROJECT_PAGE_SIZE: usize = 100;

impl SeatView {
    pub(super) fn refresh_host_project_choices(&mut self, cx: &mut Context<Self>) {
        if self.target.project.is_some() || self.target.seat != self.data.hull_seat_id() {
            return;
        }
        let data = self.data.clone();
        let target = self.target;
        self.host_project_task = Some(cx.spawn(async move |view, cx| {
            let mut projects = Vec::new();
            let mut offset = 0;
            while let Ok(page) = data.load_projects(offset, PROJECT_PAGE_SIZE).await {
                projects.extend(page.projects.into_iter().filter_map(|project| {
                    project
                        .archived_at
                        .is_none()
                        .then_some((project.id, project.name))
                }));
                let Some(next) = page.next_offset else {
                    break;
                };
                offset = next;
            }
            view.update(cx, |view, cx| {
                if view.target == target {
                    view.host_project_choices = projects;
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}
