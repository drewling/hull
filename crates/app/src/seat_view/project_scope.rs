use super::SeatView;
use gpui::Context;

const PROJECT_PAGE_SIZE: usize = 100;

impl SeatView {
    pub(crate) fn refresh_host_project_choices(&mut self, cx: &mut Context<Self>) {
        if self.target.project.is_some() || self.target.seat != self.data.hull_seat_id() {
            return;
        }
        let data = self.data.clone();
        let target = self.target;
        self.host_project_task = Some(cx.spawn(async move |view, cx| {
            let mut projects = Vec::new();
            let mut offset = 0;
            loop {
                // A failed later page does not mean previously visible projects disappeared.
                let Ok(page) = data.load_projects(offset, PROJECT_PAGE_SIZE).await else {
                    return;
                };
                projects.extend(
                    page.projects
                        .into_iter()
                        .filter(|project| project.archived_at.is_none()),
                );
                let Some(next) = page.next_offset else {
                    break;
                };
                offset = next;
            }
            let choices = projects
                .iter()
                .map(|project| {
                    let mut duplicates = projects
                        .iter()
                        .filter(|other| other.id != project.id && other.name == project.name)
                        .peekable();
                    let label = if duplicates.peek().is_none() {
                        project.name.clone()
                    } else {
                        // Start at the folder name, adding parents only to distinguish a collision.
                        let qualifier = project
                            .root
                            .ancestors()
                            .skip(1)
                            .filter_map(|parent| project.root.strip_prefix(parent).ok())
                            .find(|suffix| {
                                !duplicates.clone().any(|other| other.root.ends_with(suffix))
                            })
                            .unwrap_or(&project.root);
                        format!("{} · {}", qualifier.display(), project.name)
                    };
                    (project.id, label)
                })
                .collect();
            view.update(cx, |view, cx| {
                if view.target == target {
                    view.host_project_choices = choices;
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}
