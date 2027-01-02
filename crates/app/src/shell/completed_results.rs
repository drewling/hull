use super::*;
use crate::runtime_data::ReportError;
use hull_core::WorkDismissalIdentity;
use std::collections::{HashMap, HashSet};

pub(super) mod words;

#[derive(Clone)]
pub(super) enum CompletedResultsEvent {
    FollowUp {
        seat: hull_core::SeatId,
        follow_up: crate::seat_view::ResultFollowUp,
    },
    OpenEvidence {
        seat: hull_core::SeatId,
        selection: hull_core::WorkEvidenceArtifactSelection,
    },
}

impl gpui::EventEmitter<CompletedResultsEvent> for CompletedResults {}

pub(super) enum CompletedResultsPage {
    Loading,
    Ready(hull_runtime::ProjectCompletedWorkPage),
    Failed,
}

pub(super) const NOTHING_CLEARED: &str = "No cleared results.";

/// What a Delivered clearing control asks for.
#[derive(Clone)]
pub(super) enum ClearResults {
    /// Every result delivered up to this time, resolved to exact revisions by the Store.
    Through(hull_core::Timestamp),
    Items(HashSet<WorkDismissalIdentity>),
    /// Brings back what the last clear hid.
    Undo,
    /// Brings back every cleared result.
    Restore,
}

/// The result whose page is showing, with as much of its report as has loaded.
pub(super) struct OpenResult {
    pub(super) item: hull_core::ProjectCompletedWorkItem,
    pub(super) report: OpenReport,
    /// The row that opened it, which Back returns to.
    back: Option<FocusHandle>,
}

/// The project's Delivered results: the list on its pages and the one result that is open.
pub(super) struct CompletedResults {
    pub(super) selection: ProjectSelection,
    pub(super) data: RuntimeProjectData,
    pub(super) items: CompletedResultsPage,
    /// How many results the list was asked to show.
    pub(super) shown: usize,
    pub(super) open: Option<OpenResult>,
    /// What the last clear hid, for Undo.
    pub(super) undo: Option<HashSet<WorkDismissalIdentity>>,
    pub(super) row_focus: HashMap<hull_core::TaskId, FocusHandle>,
    /// The count being read.
    pub(super) loading: Option<usize>,
    /// The count that could not be read; what is listed stays.
    pub(super) failed: Option<usize>,
    pub(super) clearing: bool,
    /// What the last clearing control could not do, or had nothing to do.
    pub(super) notice: Option<&'static str>,
    /// The list's status line, and the title of an open result.
    pub(super) focus: FocusHandle,
    /// The open result page's scroll position.
    pub(super) scroll: gpui::ScrollHandle,
    task: Option<Task<()>>,
    refresh_pending: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum OutcomeContentState {
    #[default]
    NotLoaded,
    Loaded,
    Missing,
}

#[derive(Default)]
pub(super) struct OpenReport {
    pub(super) text: String,
    pub(super) evidence: Vec<hull_core::ArtifactRef>,
    pub(super) loading: bool,
    pub(super) content: OutcomeContentState,
    pub(super) error: Option<ReportError>,
    task: Option<Task<()>>,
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
            shown: hull_core::PROJECT_COMPLETED_WORK_PAGE_SIZE,
            open: None,
            undo: None,
            row_focus: HashMap::new(),
            loading: None,
            failed: None,
            clearing: false,
            notice: None,
            focus: cx.focus_handle().tab_stop(true),
            scroll: gpui::ScrollHandle::new(),
            task: None,
            refresh_pending: false,
        }
    }

    /// Whether these are `data`'s project's results, read from the same host.
    pub(super) fn reads(&self, data: &RuntimeProjectData) -> bool {
        self.data.project() == data.project() && self.data.host_data().same_host(&data.host_data())
    }

    /// Whether a page is being read or cleared, so list controls wait.
    pub(super) fn busy(&self) -> bool {
        self.task.is_some() || self.clearing
    }

    pub(super) fn apply_initial(
        &mut self,
        result: &Result<hull_runtime::ProjectCompletedWorkPage, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_none() && matches!(self.items, CompletedResultsPage::Loading) {
            match result {
                Ok(items) => self.show_page(items.clone(), cx),
                Err(_) => self.items = CompletedResultsPage::Failed,
            }
            self.loading = None;
            cx.notify();
        }
    }

    fn show_page(&mut self, page: hull_runtime::ProjectCompletedWorkPage, cx: &mut Context<Self>) {
        self.row_focus
            .retain(|task, _| page.items.iter().any(|item| item.task == *task));
        for item in &page.items {
            self.row_focus
                .entry(item.task)
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        // An open result that was revised, or whose report changed while loading, is read again.
        let reread = self.open.as_ref().and_then(|open| {
            let item = page.items.iter().find(|item| item.task == open.item.task)?;
            (item.task_revision != open.item.task_revision
                || item.outcome_revision != open.item.outcome_revision
                || matches!(
                    open.report.error,
                    Some(ReportError::Changed | ReportError::Unlinked)
                ))
            .then(|| item.clone())
        });
        self.items = CompletedResultsPage::Ready(page);
        if let Some(item) = reread {
            self.open = Some(OpenResult {
                item,
                report: OpenReport::default(),
                back: self.open.take().and_then(|open| open.back),
            });
            self.load_report(cx);
        }
    }

    pub(super) fn open_result(
        &mut self,
        task: hull_core::TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let CompletedResultsPage::Ready(page) = &self.items else {
            return;
        };
        let Some(item) = page.items.iter().find(|item| item.task == task) else {
            return;
        };
        let back = self.row_focus.get(&task).cloned();
        self.open_item(item.clone(), back, window, cx);
    }

    /// Shows a result's page, whether or not Delivered still lists it.
    pub(super) fn open_item(
        &mut self,
        item: hull_core::ProjectCompletedWorkItem,
        back: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open = Some(OpenResult {
            item,
            report: OpenReport::default(),
            back,
        });
        self.notice = None;
        self.scroll = gpui::ScrollHandle::new();
        self.focus.focus(window, cx);
        self.load_report(cx);
        cx.notify();
    }

    /// Returns to the list, leaving focus to whoever navigated.
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            self.notice = None;
            cx.notify();
        }
    }

    /// Returns to the list at the row that was open.
    pub(super) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.open.as_ref().and_then(|open| open.back.as_ref()) {
            focus.focus(window, cx);
        }
        self.close(cx);
    }

    /// Opens a file a delivered result names, resolved against the delivering seat's folders like
    /// a path in its chat, with the same restrictions and failure notice.
    pub(super) fn open_result_file(
        &mut self,
        context: Option<&hull_core::MessagePathContext>,
        path: std::path::PathBuf,
        fragment: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let written = path.clone();
        let Some(path) = crate::transcript::links::message_path(path, context) else {
            crate::transcript::links::notify_file_unavailable(window, cx);
            return;
        };
        let context = context.cloned();
        let data = self.data.clone();
        let project = self.selection.project();
        cx.spawn_in(window, async move |_, cx| {
            let resolved = match context {
                Some(context) if written.is_relative() && !path.exists() => {
                    data.find_linked_file(Some(project), context, written).await
                }
                _ => data.resolve_user_file_path(Some(project), path).await,
            };
            cx.update(|window, cx| match resolved {
                Ok(path) if crate::transcript::links::is_html_path(&path) => {
                    crate::transcript::links::open_html(&path, fragment.as_deref(), window, cx);
                }
                Ok(path) => crate::transcript::links::open_external_file(path, window, cx),
                Err(_) => crate::transcript::links::notify_file_unavailable(window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Opens the delivering seat at the open result without changing whether it is accepted.
    pub(super) fn follow_up(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.open.as_ref().map(|open| &open.item) else {
            return;
        };
        let Some(seat) = item.delivered_by else {
            return;
        };
        let (title, summary) = words::result_words(item);
        cx.emit(CompletedResultsEvent::FollowUp {
            seat,
            follow_up: crate::seat_view::ResultFollowUp {
                task: item.task,
                title,
                preview: summary.unwrap_or_default(),
            },
        });
    }

    pub(super) fn open_evidence(
        &mut self,
        seat: hull_core::SeatId,
        selection: hull_core::WorkEvidenceArtifactSelection,
        cx: &mut Context<Self>,
    ) {
        cx.emit(CompletedResultsEvent::OpenEvidence { seat, selection });
    }

    /// Reads the open result's whole report.
    pub(super) fn load_report(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let (task, task_revision) = (open.item.task, open.item.task_revision);
        let Some(revision) = open.item.outcome_revision else {
            open.report.content = OutcomeContentState::Missing;
            return;
        };
        let report = &mut open.report;
        if report.loading
            || report.error == Some(ReportError::Changed)
            || report.content != OutcomeContentState::NotLoaded
        {
            return;
        }
        report.loading = true;
        report.error = None;
        let data = self.data.clone();
        report.task = Some(cx.spawn(async move |this, cx| {
            let result = data.work_report(task, Some(revision)).await;
            this.update(cx, |view, cx| {
                let Some(open) = view.open.as_mut().filter(|open| {
                    open.item.task == task
                        && open.item.task_revision == task_revision
                        && open.item.outcome_revision == Some(revision)
                }) else {
                    return;
                };
                let report = &mut open.report;
                report.loading = false;
                match result {
                    Ok(Some(whole)) => {
                        report.text = whole.text;
                        report.evidence = whole.evidence;
                        report.content = OutcomeContentState::Loaded;
                    }
                    Ok(None) => report.content = OutcomeContentState::Missing,
                    Err(error) => report.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Reads the newest `count` results, replacing any read in flight.
    pub(super) fn load(&mut self, count: usize, cx: &mut Context<Self>) {
        drop(self.task.take());
        self.refresh_pending = false;
        self.request(count, cx);
    }

    pub(super) fn clear(&mut self, action: ClearResults, cx: &mut Context<Self>) {
        // Show cleared results comes from the project menu, so a page read never swallows it.
        if self.clearing || (self.task.is_some() && !matches!(action, ClearResults::Restore)) {
            return;
        }
        let data = self.data.clone();
        let undo = self.undo.clone().unwrap_or_default();
        let restoring = matches!(action, ClearResults::Restore | ClearResults::Undo);
        self.clearing = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = match action {
                ClearResults::Through(through) => {
                    data.dismiss_delivered_through(through).await.map(Some)
                }
                ClearResults::Items(items) => data
                    .set_delivered_dismissals(items.clone(), true)
                    .await
                    .map(|()| Some(items)),
                ClearResults::Undo => data
                    .set_delivered_dismissals(undo, false)
                    .await
                    .map(|()| None),
                ClearResults::Restore => match data.delivered_dismissals().await {
                    Ok(cleared) if cleared.is_empty() => Ok(Some(cleared)),
                    Ok(cleared) => data
                        .set_delivered_dismissals(cleared, false)
                        .await
                        .map(|()| None),
                    Err(error) => Err(error),
                },
            };
            this.update(cx, |view, cx| {
                view.clearing = false;
                match result {
                    // Only a restore with nothing cleared reports an empty set.
                    Ok(Some(cleared)) if restoring && cleared.is_empty() => {
                        view.notice = Some(NOTHING_CLEARED);
                    }
                    Ok(cleared) => {
                        view.undo = cleared.filter(|cleared| !cleared.is_empty());
                        view.open = None;
                        view.load(view.shown, cx);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "delivered results could not be cleared or restored");
                        view.notice = Some(if restoring {
                            "Couldn’t bring back cleared results. Try again."
                        } else {
                            "Couldn’t clear. Try again."
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.request(self.shown, cx);
    }

    fn request(&mut self, count: usize, cx: &mut Context<Self>) {
        self.failed = None;
        self.loading = Some(count);
        if !matches!(self.items, CompletedResultsPage::Ready(_)) {
            self.items = CompletedResultsPage::Loading;
        }
        let selection = self.selection;
        let data = self.data.clone();
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.completed_work_page(count).await;
            this.update(cx, |view, cx| {
                if view.selection != selection || view.loading != Some(count) {
                    return;
                }
                view.loading = None;
                drop(view.task.take());
                match result {
                    Ok(items) => {
                        view.shown = count;
                        view.show_page(items, cx);
                    }
                    Err(_) if matches!(view.items, CompletedResultsPage::Ready(_)) => {
                        view.failed = Some(count);
                    }
                    Err(_) => view.items = CompletedResultsPage::Failed,
                }
                if std::mem::take(&mut view.refresh_pending) {
                    view.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }
}
