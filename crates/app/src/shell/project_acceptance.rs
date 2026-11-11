use super::*;

impl AppShell {
    pub(super) fn accept_completed_work(
        &mut self,
        task: hull_core::TaskId,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let Some(home) = self.project_home.as_mut() else {
            return;
        };
        if home.accepting_work.is_some() {
            return;
        }
        home.accepting_work = Some(task);
        home.acceptance_error = None;
        home.acceptance_notice = None;
        let title = match &home.completed_work {
            ProjectHomeSection::Ready(items) => items
                .iter()
                .find(|item| item.task == task)
                .map(|item| item.title.clone()),
            _ => None,
        };
        let selection = home.selection;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.accept_completed_work(task).await;
            this.update(cx, |shell, cx| {
                let Some(home) = shell
                    .project_home
                    .as_mut()
                    .filter(|home| home.selection == selection)
                else {
                    return;
                };
                home.accepting_work = None;
                if result.is_err() {
                    home.acceptance_error = Some("Couldn't accept this result. Try again.".into());
                } else {
                    home.acceptance_notice = title.map(|title| format!("Accepted: {title}"));
                    let offset = home.completed_work_offset;
                    shell.load_completed_work_page(offset, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    pub(super) fn load_completed_work_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let Some(home) = self.project_home.as_mut() else {
            return;
        };
        if home.accepting_work.is_some()
            || matches!(home.completed_work, ProjectHomeSection::Loading)
        {
            return;
        }
        let selection = home.selection;
        home.completed_work_offset = offset;
        home.completed_work = ProjectHomeSection::Loading;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.completed_work_page(offset).await;
            this.update(cx, |shell, cx| {
                let Some(home) = shell.project_home.as_mut().filter(|home| {
                    home.selection == selection && home.completed_work_offset == offset
                }) else {
                    return;
                };
                home.completed_work = match result {
                    Ok(items) => ProjectHomeSection::Ready(items),
                    Err(error) => ProjectHomeSection::Failed(error),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
