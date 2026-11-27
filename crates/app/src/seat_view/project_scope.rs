use super::SeatView;
use gpui::Context;
use std::collections::HashSet;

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
                projects.extend(page.projects);
                let Some(next) = page.next_offset else {
                    break;
                };
                offset = next;
            }
            projects.retain(|project| project.archived_at.is_none());
            // Reserve literal names before assigning any generated labels.
            let mut labels = HashSet::new();
            labels.extend(projects.iter().map(|project| project.name.clone()));
            let choices = projects
                .iter()
                .filter_map(|project| {
                    let mut duplicates = projects
                        .iter()
                        .filter(|other| other.id != project.id && other.name == project.name)
                        .peekable();
                    let label = if duplicates.peek().is_none() {
                        project.name.clone()
                    } else {
                        // Start at the folder name, adding parents only to distinguish a collision.
                        let qualified = project
                            .root
                            .ancestors()
                            .skip(1)
                            .filter_map(|parent| project.root.strip_prefix(parent).ok())
                            .filter(|suffix| {
                                !duplicates.clone().any(|other| other.root.ends_with(suffix))
                            })
                            .chain(std::iter::once(project.root.as_path()))
                            .map(|suffix| format!("{} · {}", suffix.display(), project.name));
                        let numbered = (2_u64..).map(|number| {
                            format!("{} ({number}) · {}", project.root.display(), project.name)
                        });
                        qualified
                            .chain(numbered)
                            .find(|label| labels.insert(label.clone()))?
                    };
                    Some((project.id, label))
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
