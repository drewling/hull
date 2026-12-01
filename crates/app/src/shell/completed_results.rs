use super::*;
use std::collections::HashMap;

mod continuations;
pub(super) mod evidence;

pub(super) enum CompletedResultsPage {
    Loading,
    Ready(hull_runtime::ProjectCompletedWorkPage),
    Failed(Rc<()>),
}

pub(super) struct CompletedResults {
    pub(super) selection: ProjectSelection,
    pub(super) data: RuntimeProjectData,
    pub(super) items: CompletedResultsPage,
    pub(super) offset: usize,
    pub(super) loading_offset: Option<usize>,
    pub(super) accepting: Option<hull_core::TaskId>,
    pub(super) error: Option<String>,
    pub(super) accept_error: bool,
    pub(super) notice: Option<String>,
    pub(super) focus: FocusHandle,
    pub(super) action_context: tokio_util::sync::CancellationToken,
    pub(super) task: Option<Task<()>>,
    pub(super) refresh_pending: bool,
    pub(super) details: HashMap<hull_core::TaskId, CompletedWorkDetail>,
    pub(super) evidence_artifact: Option<EvidenceArtifactContinuation>,
}

#[derive(Default)]
pub(super) struct CompletedWorkDetail {
    pub(super) title: Option<TitleContinuation>,
    pub(super) outcome: Option<OutcomeContinuation>,
}

#[derive(Default)]
pub(super) struct TitleContinuation {
    pub(super) text: String,
    pub(super) total_bytes: Option<u64>,
    pub(super) next: Option<hull_core::ProjectTaskTitleCursor>,
    pub(super) loading: bool,
    pub(super) loaded: bool,
    pub(super) error: Option<Rc<ContinuationError>>,
    task: Option<Task<()>>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum OutcomeContentState {
    #[default]
    NotLoaded,
    Loaded,
    Missing,
}

#[derive(Default)]
pub(super) struct OutcomeContinuation {
    pub(super) text: String,
    pub(super) total_text_bytes: Option<u64>,
    pub(super) evidence: Vec<hull_core::ArtifactRef>,
    pub(super) total_evidence: Option<u64>,
    pub(super) next: Option<hull_core::WorkOutcomeCursor>,
    pub(super) loading: bool,
    pub(super) content: OutcomeContentState,
    pub(super) error: Option<Rc<ContinuationError>>,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct EvidenceArtifactContinuation {
    pub(super) selection: Option<hull_core::WorkEvidenceArtifactSelection>,
    pub(super) text: Option<Rc<str>>,
    pub(super) visible_chars: usize,
    pub(super) loading: bool,
    pub(super) error: Option<Rc<ContinuationError>>,
    task: Option<Task<()>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ContinuationError {
    Request,
    Changed,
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
            items: CompletedResultsPage::Loading,
            offset: 0,
            loading_offset: None,
            accepting: None,
            error: None,
            accept_error: false,
            notice: None,
            focus: cx.focus_handle().tab_stop(true),
            action_context: tokio_util::sync::CancellationToken::new(),
            task: None,
            refresh_pending: false,
            details: HashMap::new(),
            evidence_artifact: None,
        }
    }

    pub(super) fn status(&self, items: &[hull_core::ProjectCompletedWorkItem]) -> String {
        self.error
            .as_ref()
            .map(|error| {
                if self.accept_error {
                    format!("Couldn't accept this result. Try again. {error}")
                } else {
                    error.clone()
                }
            })
            .or_else(|| {
                self.accept_error
                    .then(|| "Couldn't accept this result. Try again.".to_owned())
            })
            .or_else(|| self.notice.clone())
            .unwrap_or_else(|| {
                if self.accepting.is_some() {
                    "Accepting result…".to_owned()
                } else if self.loading_offset.is_some() {
                    "Loading results…".to_owned()
                } else if items.is_empty() {
                    "No more results".to_owned()
                } else if items.len() == 1 {
                    format!("Showing result {}", self.offset.saturating_add(1))
                } else {
                    format!(
                        "Showing results {}–{}",
                        self.offset.saturating_add(1),
                        self.offset.saturating_add(items.len())
                    )
                }
            })
    }

    pub(super) fn apply_initial(
        &mut self,
        result: &Result<hull_runtime::ProjectCompletedWorkPage, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_none()
            && self.offset == 0
            && self.accepting.is_none()
            && matches!(self.items, CompletedResultsPage::Loading)
        {
            self.items = match result {
                Ok(items) => CompletedResultsPage::Ready(items.clone()),
                Err(_) => CompletedResultsPage::Failed(Rc::new(())),
            };
            self.loading_offset = None;
            cx.notify();
        }
    }

    pub(super) fn accept(
        &mut self,
        rendered: &hull_core::ProjectCompletedWorkItem,
        selection: ProjectSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_some() || self.accepting.is_some() || self.selection != selection {
            return;
        }
        let CompletedResultsPage::Ready(items) = &self.items else {
            return;
        };
        let Some(item) = items.items.iter().find(|item| {
            item.task == rendered.task
                && item.task_revision == rendered.task_revision
                && item.outcome_revision == rendered.outcome_revision
                && item.accepted_at.is_none()
        }) else {
            return;
        };
        let task = item.task;
        let notice = if item.title_truncated {
            "Accepted result.".to_owned()
        } else {
            format!("Accepted: {}", item.title)
        };
        self.focus.focus(window, cx);
        self.evidence_artifact = None;
        self.loading_offset = None;
        self.refresh_pending = false;
        self.accepting = Some(task);
        self.error = None;
        self.accept_error = false;
        self.notice = None;
        let data = self.data.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.accept_completed_work(task).await;
            this.update(cx, |view, cx| {
                view.accepting = None;
                if result.is_err() {
                    view.accept_error = true;
                    if std::mem::take(&mut view.refresh_pending) {
                        view.refresh(cx);
                    }
                } else {
                    view.notice = Some(notice);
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
        self.accept_error = false;
        self.request_page(offset, cx);
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() || self.accepting.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.request_page(self.offset, cx);
    }

    fn request_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.accepting.is_some() {
            return;
        }
        self.evidence_artifact = None;
        self.details.clear();
        self.error = None;
        self.loading_offset = Some(offset);
        if !matches!(self.items, CompletedResultsPage::Ready(_)) {
            self.offset = offset;
            self.items = CompletedResultsPage::Loading;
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
                if view.selection != selection || view.loading_offset != Some(offset) {
                    return;
                }
                view.loading_offset = None;
                match result {
                    Ok(items) => {
                        view.offset = offset;
                        view.items = CompletedResultsPage::Ready(items);
                        view.error = None;
                    }
                    Err(_) if matches!(view.items, CompletedResultsPage::Ready(_)) => {
                        view.error = Some(
                            "Couldn't load results. The last loaded page is still shown.".into(),
                        );
                    }
                    Err(_) => view.items = CompletedResultsPage::Failed(Rc::new(())),
                }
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
