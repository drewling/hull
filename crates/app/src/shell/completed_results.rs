use super::*;
use crate::voice_preferences::VoicePreferences;
use hull_core::ClearedResults;
use std::collections::HashMap;

mod continuations;
pub(super) mod evidence;

/// Asks the shell to open the delivering seat's chat with the result as context.
pub(super) struct FollowUpResult {
    pub(super) seat: hull_core::SeatId,
    pub(super) follow_up: crate::seat_view::ResultFollowUp,
}

impl gpui::EventEmitter<FollowUpResult> for CompletedResults {}

pub(super) enum CompletedResultsPage {
    Loading,
    Ready(hull_runtime::ProjectCompletedWorkPage),
    Failed(Rc<()>),
}

pub(super) struct CompletedResults {
    pub(super) selection: ProjectSelection,
    pub(super) scope: hull_core::Scope,
    pub(super) data: RuntimeProjectData,
    pub(super) items: CompletedResultsPage,
    pub(super) offset: usize,
    pub(super) cleared: ClearedResults,
    pub(super) undo: Option<ClearedResults>,
    pub(super) expanded: std::collections::HashSet<hull_core::TaskId>,
    pub(super) loading_offset: Option<usize>,
    pub(super) accepting: Option<hull_core::TaskId>,
    pub(super) error: Option<String>,
    pub(super) accept_error: bool,
    pub(super) notice: Option<String>,
    pub(super) focus: FocusHandle,
    window: gpui::AnyWindowHandle,
    dismissed_failure: Option<Rc<()>>,
    failed_page: Option<(usize, Rc<()>)>,
    pub(super) action_context: tokio_util::sync::CancellationToken,
    pub(super) task: Option<Task<()>>,
    pub(super) refresh_pending: bool,
    pub(super) details: HashMap<hull_core::TaskId, CompletedWorkDetail>,
    /// Invalidates title and outcome continuations when a result page is replaced.
    pub(super) details_generation: usize,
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
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            selection,
            scope: hull_core::Scope::of_project(selection.project()),
            data,
            items: CompletedResultsPage::Loading,
            offset: 0,
            cleared: cx
                .try_global::<VoicePreferences>()
                .and_then(|prefs| prefs.cleared_results.get(&selection.project()))
                .cloned()
                .unwrap_or_default(),
            undo: None,
            expanded: Default::default(),
            loading_offset: None,
            accepting: None,
            error: None,
            accept_error: false,
            notice: None,
            focus: cx.focus_handle().tab_stop(true),
            window,
            dismissed_failure: None,
            failed_page: None,
            action_context: tokio_util::sync::CancellationToken::new(),
            task: None,
            refresh_pending: false,
            details: HashMap::new(),
            details_generation: 0,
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
                } else if self.offset == 0 && items.len() == 1 {
                    String::new()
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
        if self.scope.mission().is_none()
            && self.task.is_none()
            && self.offset == 0
            && self.accepting.is_none()
            && matches!(self.items, CompletedResultsPage::Loading)
        {
            if self.cleared != ClearedResults::default() {
                self.request_page(0, cx);
                return;
            }
            self.items = match result {
                Ok(items) => CompletedResultsPage::Ready(items.clone()),
                Err(_) => CompletedResultsPage::Failed(Rc::new(())),
            };
            self.loading_offset = None;
            self.load_visible_results(cx);
            self.sync_load_toast(cx);
            cx.notify();
        }
    }

    /// Fetches each shown result's full title, text and files so they can be read and opened
    /// without another step.
    pub(super) fn load_visible_results(&mut self, cx: &mut Context<Self>) {
        let CompletedResultsPage::Ready(page) = &self.items else {
            return;
        };
        for item in page.items.clone() {
            self.load_full_title(&item, cx);
            self.load_full_outcome(&item, cx);
        }
    }

    pub(super) fn sync_load_toast(&self, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let window = self.window;
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, cx| view.show_load_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_load_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("completed-results-load", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let (target, failure) = match (&self.items, &self.failed_page) {
            (CompletedResultsPage::Failed(failure), _) => (self.offset, failure),
            (CompletedResultsPage::Ready(_), Some((target, failure))) => (*target, failure),
            _ => return,
        };
        if self.action_context.is_cancelled()
            || self
                .dismissed_failure
                .as_ref()
                .is_some_and(|dismissed| Rc::ptr_eq(dismissed, failure))
        {
            return;
        }
        let failure = failure.clone();
        let dismiss_failure = failure.clone();
        let dismiss = cx.weak_entity();
        let retry = cx.weak_entity();
        let offset = self.offset;
        window.push_toast(crate::toast_stack::Notice::error()
            .id1::<Self>(key).message("Couldn’t load results.")
            .with_dismiss("completed-results-dismiss")
            .on_dismiss(move |_, cx| {
                dismiss.update(cx, |view, cx| {
                    if matches!(&view.items, CompletedResultsPage::Failed(current) if Rc::ptr_eq(current, &dismiss_failure))
                        || matches!(&view.failed_page, Some((_, current)) if Rc::ptr_eq(current, &dismiss_failure)) {
                        view.dismissed_failure = Some(dismiss_failure.clone());
                        cx.notify();
                    }
                }).ok();
            })
            .action(move |_, _| {
                let weak = retry.clone(); let failure = failure.clone();
                crate::components::toast_retry("completed-results-retry")
                    .debug_selector(|| "retry-completed-results".to_owned())
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |view, cx| {
                            if !view.action_context.is_cancelled() && view.offset == offset
                                && view.loading_offset.is_none() && view.accepting.is_none()
                                && (matches!(&view.items, CompletedResultsPage::Failed(current) if Rc::ptr_eq(current, &failure))
                                    || matches!(&view.failed_page, Some((failed_target, current)) if *failed_target == target && Rc::ptr_eq(current, &failure)))
                                && !view.dismissed_failure.as_ref().is_some_and(|dismissed| Rc::ptr_eq(dismissed, &failure)) {
                                view.focus.focus(window, cx);
                                view.notice = None;
                                view.load_page(target, cx);
                            }
                        }).ok();
                    })
            }), cx);
    }

    /// Opens a file a delivered result names, resolved against the delivering seat's folders like
    /// a path in its chat, with the same restrictions and failure notice.
    pub(super) fn open_result_file(
        &mut self,
        context: Option<hull_core::MessagePathContext>,
        mut path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let project = self.selection.project();
        cx.spawn_in(window, async move |_, cx| {
            let resolved = if path.is_relative() && !path.starts_with("~") {
                match context {
                    Some(context) => {
                        path = context.folders.resolve(&context.working_directory, &path);
                        data.resolve_user_file_path(Some(project), path).await
                    }
                    None => Err("The original file folder is unavailable.".to_owned()),
                }
            } else {
                data.resolve_user_file_path(Some(project), path).await
            };
            cx.update(|window, cx| match resolved {
                Ok(path) => crate::transcript::links::open_external_file(path, window, cx),
                Err(_) => crate::transcript::links::notify_file_unavailable(window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Opens the delivering seat at `item` without changing whether it is accepted.
    pub(super) fn follow_up(
        &mut self,
        item: &hull_core::ProjectCompletedWorkItem,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = item.delivered_by else {
            return;
        };
        cx.emit(FollowUpResult {
            seat,
            follow_up: crate::seat_view::ResultFollowUp {
                task: item.task,
                title: item.title.clone(),
                preview: item.result_preview.clone().unwrap_or_default(),
            },
        });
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

    pub(super) fn set_cleared(&mut self, filter: ClearedResults, cx: &mut Context<Self>) {
        if self.task.is_some() || self.accepting.is_some() || self.action_context.is_cancelled() {
            return;
        }
        if let Err(error) = cx
            .global_mut::<VoicePreferences>()
            .save_cleared_results(self.selection.project(), filter.clone())
        {
            self.error = Some(error);
            cx.notify();
            return;
        }
        self.undo = if self.undo.as_ref() == Some(&filter) {
            None
        } else {
            Some(self.cleared.clone())
        };
        self.cleared = filter;
        self.notice = None;
        self.load_page(0, cx);
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() || self.accepting.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.request_page(self.offset, cx);
    }

    pub(super) fn set_scope(&mut self, scope: hull_core::Scope, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        // A page read belongs to its old scope. Let a pending acceptance finish.
        drop(self.task.take());
        self.scope = scope;
        self.items = CompletedResultsPage::Loading;
        self.offset = 0;
        self.notice = None;
        self.undo = None;
        self.refresh_pending = false;
        self.refresh(cx);
        cx.notify();
    }

    fn request_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.accepting.is_some() {
            return;
        }
        self.evidence_artifact = None;
        self.details_generation = self.details_generation.wrapping_add(1);
        self.details.clear();
        self.error = None;
        self.failed_page = None;
        self.loading_offset = Some(offset);
        if !matches!(self.items, CompletedResultsPage::Ready(_)) {
            self.offset = offset;
            self.items = CompletedResultsPage::Loading;
        }
        let selection = self.selection;
        let scope = self.scope;
        let data = self.data.clone();
        let cleared = self.cleared.clone();
        self.sync_load_toast(cx);
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.completed_work_page(scope, offset, cleared).await;
            this.update(cx, |view, cx| {
                if view.selection != selection
                    || view.scope != scope
                    || view.loading_offset != Some(offset)
                {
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
                        view.failed_page = Some((offset, Rc::new(())));
                    }
                    Err(_) => view.items = CompletedResultsPage::Failed(Rc::new(())),
                }
                drop(view.task.take());
                view.load_visible_results(cx);
                view.sync_load_toast(cx);
                if std::mem::take(&mut view.refresh_pending) {
                    view.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }
}
