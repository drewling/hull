use super::*;

pub(super) struct CompletedResults {
    pub(super) selection: ProjectSelection,
    pub(super) data: RuntimeProjectData,
    pub(super) items: ProjectHomeSection<Vec<hull_core::WorkSnapshot>>,
    pub(super) offset: usize,
    pub(super) accepting: Option<hull_core::TaskId>,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
    pub(super) focus: FocusHandle,
    pub(super) task: Option<Task<()>>,
    pub(super) refresh_pending: bool,
}

impl CompletedResults {
    pub(super) fn new(
        data: RuntimeProjectData,
        selection: ProjectSelection,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            selection,
            data,
            items: ProjectHomeSection::Loading,
            offset: 0,
            accepting: None,
            error: None,
            notice: None,
            focus: cx.focus_handle().tab_stop(true),
            task: None,
            refresh_pending: false,
        }
    }

    pub(super) fn apply_initial(
        &mut self,
        result: &Result<Vec<hull_core::WorkSnapshot>, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_none()
            && self.offset == 0
            && self.accepting.is_none()
            && matches!(self.items, ProjectHomeSection::Loading)
        {
            self.items = match result {
                Ok(items) => ProjectHomeSection::Ready(items.clone()),
                Err(error) => ProjectHomeSection::Failed(error.clone()),
            };
            cx.notify();
        }
    }

    pub(super) fn accept(&mut self, task: hull_core::TaskId, cx: &mut Context<Self>) {
        if self.accepting.is_some() {
            return;
        }
        drop(self.task.take());
        self.refresh_pending = false;
        self.accepting = Some(task);
        self.error = None;
        self.notice = None;
        let title = match &self.items {
            ProjectHomeSection::Ready(items) => items
                .iter()
                .find(|item| item.task == task)
                .map(|item| item.title.clone()),
            _ => None,
        };
        let data = self.data.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.accept_completed_work(task).await;
            this.update(cx, |view, cx| {
                view.accepting = None;
                if result.is_err() {
                    view.error = Some("Couldn't accept this result. Try again.".into());
                    if std::mem::take(&mut view.refresh_pending) {
                        view.refresh(cx);
                    }
                } else {
                    view.notice = title.map(|title| format!("Accepted: {title}"));
                    view.load_page(view.offset, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn load_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        drop(self.task.take());
        self.refresh_pending = false;
        self.request_page(offset, false, cx);
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() || self.accepting.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.request_page(self.offset, true, cx);
    }

    fn request_page(&mut self, offset: usize, background: bool, cx: &mut Context<Self>) {
        if self.accepting.is_some() {
            return;
        }
        self.offset = offset;
        if !background || !matches!(self.items, ProjectHomeSection::Ready(_)) {
            self.items = ProjectHomeSection::Loading;
        }
        let selection = self.selection;
        let data = self.data.clone();
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            #[cfg(test)]
            super::project_events::tests::observe_page_request(selection.project());
            let result = data.completed_work_page(offset).await;
            #[cfg(test)]
            super::project_events::tests::wait_for_request(
                selection.project(),
                super::project_events::tests::RequestKind::Page,
            )
            .await;
            this.update(cx, |view, cx| {
                if view.selection != selection || view.offset != offset {
                    return;
                }
                view.items = match result {
                    Ok(items) => ProjectHomeSection::Ready(items),
                    Err(error) => ProjectHomeSection::Failed(error),
                };
                drop(view.task.take());
                if std::mem::take(&mut view.refresh_pending) {
                    view.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }
}
