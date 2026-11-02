//! What Hull has learned about how the owner decides: beliefs per dimension,
//! the answers behind them, and the controls to correct, forget or rebuild.
//!
//! `interaction` holds the pure key and selection rules, `render` the page
//! frame and states, `beliefs` and `evidence` the two lists.

mod beliefs;
mod evidence;
mod import;
mod interaction;
#[cfg(test)]
mod recovery_focus_tests;
mod render;
#[cfg(test)]
mod tests;

use gpui::{
    Bounds, Context, Entity, FocusHandle, Focusable, Pixels, ScrollHandle, Task, Window, point,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use hull_core::{
    Actor, CommandId, EvidenceEpisode, EvidenceEpisodeInput, EvidenceTrust, LearningControls,
    ModelScope,
};
use hull_runtime::CorrectUserModelEvidenceInput;
use std::time::Duration;
use std::{cell::Cell, cell::RefCell, rc::Rc};

use crate::shell::runtime_data::{
    ProjectSelection, RuntimeProjectData, user_model::UserModelBundle,
};
use import::ImportPanelState;
use interaction::{
    BeliefEscapeTarget, BeliefRowId, CorrectionKeyAction, CorrectionTarget,
    ForgetConfirmationKeyAction, UpdateKeyAction, UpdateReadiness, UserModelActivity,
    UserModelTabStop, belief_escape_target, correction_key_action, correction_key_chord,
    forget_confirmation_key_action, model_controls_enabled, model_update_state_reason,
    move_belief_selection, next_user_model_tab_stop, schedule_list_focus_restore,
    selected_belief_action, selected_belief_source, toggle_selected_belief_expansion,
    update_disabled_reason, update_key_action,
};

struct EvidenceRenderContext<'a> {
    row_id: &'a BeliefRowId,
    dimension: hull_core::ModelDimension,
    index: usize,
    theme: &'a crate::theme::Theme,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum EvidencePageState {
    #[default]
    Idle,
    Loading,
    Failed,
}

/// Lets native captures show the failed Update now notice without dispatching a provider request.
#[cfg(debug_assertions)]
fn user_model_update_error_capture_fixture() -> bool {
    std::env::var_os("HULL_USER_MODEL_CAPTURE_UPDATE_ERROR").is_some_and(|value| value == "1")
}

#[cfg(not(debug_assertions))]
fn user_model_update_error_capture_fixture() -> bool {
    false
}

#[cfg(debug_assertions)]
fn user_model_error_capture_fixture() -> bool {
    std::env::var_os("HULL_USER_MODEL_CAPTURE_ERROR").is_some_and(|value| value == "1")
}

#[cfg(not(debug_assertions))]
fn user_model_error_capture_fixture() -> bool {
    false
}

pub(crate) struct UserModelView {
    data: RuntimeProjectData,
    selection: ProjectSelection,
    scope: ModelScope,
    bundle: Option<UserModelBundle>,
    loading: bool,
    failed: bool,
    evidence_page: EvidencePageState,
    notice: Option<String>,
    notice_is_error: bool,
    notice_revision: u64,
    notice_fading_revision: Option<u64>,
    expanded: Option<hull_core::EvidenceEpisodeId>,
    correcting: Option<CorrectionTarget>,
    pending_list_focus_restore: Option<FocusHandle>,
    forgetting: Option<hull_core::ModelSourceId>,
    activity: UserModelActivity,
    correction_input: Entity<InputState>,
    why_input: Entity<InputState>,
    _correction_subscription: gpui::Subscription,
    _why_subscription: gpui::Subscription,
    load_task: Option<Task<()>>,
    list_focus: FocusHandle,
    scope_focus: FocusHandle,
    learn_focus: FocusHandle,
    suggest_focus: FocusHandle,
    update_focus: FocusHandle,
    expanded_belief: Option<BeliefRowId>,
    show_all_evidence: Option<BeliefRowId>,
    show_all_focus: RefCell<Option<(BeliefRowId, FocusHandle)>>,
    pending_show_all_reveal: Rc<Cell<bool>>,
    selected_belief: Option<BeliefRowId>,
    import_panel: ImportPanelState,
    import_focus: FocusHandle,
    scroll_handle: ScrollHandle,
    pending_belief_reveal: Rc<Cell<bool>>,
}

impl UserModelView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = ModelScope::Project(data.project());
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let correction_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("What should Hull know instead?"));
        let why_input = cx.new(|cx| InputState::new(window, cx).placeholder("Why? (optional)"));
        let correction_subscription = cx.subscribe(&correction_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let why_subscription = cx.subscribe(&why_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let scroll_handle = ScrollHandle::new();
        let mut view = Self {
            data,
            selection,
            scope,
            bundle: None,
            loading: false,
            failed: false,
            evidence_page: EvidencePageState::Idle,
            notice: None,
            notice_is_error: false,
            notice_revision: 0,
            notice_fading_revision: None,
            expanded: None,
            expanded_belief: None,
            show_all_evidence: None,
            show_all_focus: RefCell::new(None),
            pending_show_all_reveal: Rc::new(Cell::new(false)),
            correcting: None,
            pending_list_focus_restore: None,
            forgetting: None,
            activity: UserModelActivity::Idle,
            correction_input,
            why_input,
            _correction_subscription: correction_subscription,
            _why_subscription: why_subscription,
            load_task: None,
            // `tab_stop(true)` on a div only applies to handles it creates, so
            // tracked handles must carry it too or the window tab order skips
            // them when it moves to or from Retry and Go to Inbox.
            list_focus: cx.focus_handle().tab_stop(true),
            scope_focus: cx.focus_handle().tab_stop(true),
            learn_focus: cx.focus_handle().tab_stop(true),
            suggest_focus: cx.focus_handle().tab_stop(true),
            update_focus: cx.focus_handle().tab_stop(true),
            selected_belief: None,
            import_panel: ImportPanelState::default(),
            import_focus: cx.focus_handle().tab_stop(true),
            scroll_handle,
            pending_belief_reveal: Rc::new(Cell::new(false)),
        };
        view.reload(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() == data.project() {
            return;
        }
        self.data = data;
        self.scope = ModelScope::Project(self.data.project());
        self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.bundle = None;
        self.expanded = None;
        self.expanded_belief = None;
        self.show_all_evidence = None;
        self.selected_belief = None;
        self.pending_belief_reveal.set(false);
        self.correcting = None;
        self.import_panel = ImportPanelState::default();
        self.activity = UserModelActivity::Idle;
        self.reload(cx);
    }

    pub(crate) fn focus_scope(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.scope_focus.focus(window, cx);
    }

    #[cfg(test)]
    pub(crate) fn scope_focus_handle_for_test(&self) -> FocusHandle {
        self.scope_focus.clone()
    }

    #[cfg(test)]
    pub(crate) fn update_and_import_focus_handles_for_test(&self) -> (FocusHandle, FocusHandle) {
        (self.update_focus.clone(), self.import_focus.clone())
    }

    /// Whether `render_body` draws the belief list, the only body tab stop
    /// this view routes to itself.
    fn shows_belief_list(&self) -> bool {
        self.bundle
            .as_ref()
            .is_some_and(|bundle| bundle.snapshot.active_revision.is_some())
    }

    fn shows_import_panel(&self) -> bool {
        self.bundle
            .as_ref()
            .is_some_and(|bundle| bundle.snapshot.active_revision.is_some())
            || self.import_panel.preview.is_some()
            || self.import_panel.loading
            || self.import_panel.error.is_some()
    }

    fn shows_empty_import_action(&self) -> bool {
        self.bundle
            .as_ref()
            .is_some_and(|bundle| bundle.snapshot.active_revision.is_none())
            && !self.shows_import_panel()
    }

    fn has_import_tab_stop(&self) -> bool {
        (self.shows_import_panel() || self.shows_empty_import_action())
            && !self.import_action_disabled()
    }

    pub(crate) fn focus_tab_stop(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = if self.list_focus.is_focused(window) {
            // Child actions inside the beliefs list keep native Tab order so the evidence
            // disclosure button is reachable in both directions. The list itself remains a
            // composite stop in the page-level focus cycle.
            Some(UserModelTabStop::Beliefs)
        } else if self.import_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Import)
        } else if self.update_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Update)
        } else if self.suggest_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Suggest)
        } else if self.learn_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Learn)
        } else if self.scope_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Scope)
        } else {
            None
        };
        let Some(current) = current else {
            return false;
        };
        let entering_show_all = (!backwards && current == UserModelTabStop::Beliefs)
            || (backwards && current == UserModelTabStop::Import);
        if entering_show_all && self.shows_belief_list() {
            let focus = self
                .show_all_focus
                .borrow()
                .as_ref()
                .filter(|(row_id, _)| self.expanded_belief.as_ref() == Some(row_id))
                .map(|(_, focus)| focus.clone());
            if let Some(focus) = focus {
                focus.focus(window, cx);
                self.pending_show_all_reveal.set(true);
                cx.notify();
                return true;
            }
        }
        let Some(next) = next_user_model_tab_stop(current, backwards) else {
            return false;
        };
        if self.failed
            && self.shows_empty_import_action()
            && ((current == UserModelTabStop::Update && !backwards)
                || (current == UserModelTabStop::Import && backwards))
        {
            // The retained empty bundle draws Retry before its empty-state
            // Import action. Let native traversal visit Retry in both directions.
            return false;
        }
        if self.failed && current == UserModelTabStop::Beliefs && backwards {
            // Retry is rendered immediately before the belief list on failed
            // reloads. Let native reverse traversal visit it before any
            // control higher in the Learned view.
            return false;
        }
        // Loading and initial failure states do not draw an Import control.
        // Let native Tab reach their visible recovery control, or leave this
        // page when there is no body control, instead of focusing a hidden
        // handle.
        if next == UserModelTabStop::Import && !self.has_import_tab_stop() {
            return false;
        }
        // Without a belief list the body shows its own control instead
        // (Retry or Import). Move to the next stop actually drawn so
        // focus never lands on a list that is not on screen.
        if next == UserModelTabStop::Beliefs && !self.shows_belief_list() {
            window.focus_next(cx);
            cx.notify();
            return true;
        }
        if next == UserModelTabStop::Beliefs {
            let rows = self.belief_rows();
            if !self
                .selected_belief
                .as_ref()
                .is_some_and(|selected| rows.contains(selected))
            {
                self.selected_belief = rows.first().cloned();
            }
            self.pending_belief_reveal.set(true);
        }
        if current == UserModelTabStop::Import && !backwards {
            window.focus_next(cx);
            cx.notify();
            return true;
        }
        let next_focus = match next {
            UserModelTabStop::Scope => &self.scope_focus,
            UserModelTabStop::Learn => &self.learn_focus,
            UserModelTabStop::Suggest => &self.suggest_focus,
            UserModelTabStop::Update => &self.update_focus,
            UserModelTabStop::Import => &self.import_focus,
            UserModelTabStop::Beliefs => &self.list_focus,
        };
        next_focus.focus(window, cx);
        cx.notify();
        true
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.selection = selection;
        self.import_panel = ImportPanelState::default();
        self.evidence_page = EvidencePageState::Idle;
        if user_model_error_capture_fixture() {
            self.loading = false;
            self.failed = true;
            self.bundle = None;
            cx.notify();
            return;
        }
        let scope = self.scope.clone();
        let data = self.data.clone();
        self.loading = true;
        self.failed = false;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_user_model(selection, scope).await;
            let _ = this.update(cx, |this, cx| {
                if outcome.selection != this.selection {
                    return;
                }
                this.loading = false;
                this.failed = outcome.result.is_err();
                if let Ok(bundle) = outcome.result {
                    this.bundle = Some(bundle);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_more_evidence(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.evidence_page == EvidencePageState::Loading {
            return;
        }
        let Some(bundle) = self.bundle.as_ref() else {
            return;
        };
        let Some(cursor) = bundle.evidence.next.clone() else {
            return;
        };
        let model = bundle.snapshot.model;
        let scope = self.scope.clone();
        let selection = self.selection;
        let data = self.data.clone();
        self.evidence_page = EvidencePageState::Loading;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = data
                .load_user_model_evidence_page(model, scope.clone(), cursor.clone())
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection || this.scope != scope {
                    return;
                }
                this.evidence_page = EvidencePageState::Idle;
                let Some(bundle) = this.bundle.as_mut() else {
                    this.evidence_page = EvidencePageState::Failed;
                    cx.notify();
                    return;
                };
                if bundle.snapshot.model != model || bundle.evidence.next.as_ref() != Some(&cursor)
                {
                    return;
                }
                this.evidence_page =
                    if evidence::append_evidence_page(&mut bundle.evidence, &cursor, result) {
                        EvidencePageState::Idle
                    } else {
                        EvidencePageState::Failed
                    };
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_scope(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_busy() {
            return;
        }
        self.scope = match self.scope {
            ModelScope::Project(_) => ModelScope::OwnerGlobal,
            ModelScope::OwnerGlobal => ModelScope::Project(self.data.project()),
        };
        self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.bundle = None;
        self.expanded = None;
        self.expanded_belief = None;
        self.show_all_evidence = None;
        self.selected_belief = None;
        self.correcting = None;
        self.activity = UserModelActivity::Idle;
        self.reload(cx);
    }

    fn toggle_control(&mut self, learning: bool, cx: &mut Context<Self>) {
        let Some(bundle) = &self.bundle else {
            return;
        };
        if !model_controls_enabled(
            self.bundle.is_some(),
            self.loading,
            self.failed,
            self.activity,
        ) {
            return;
        }
        self.import_panel = ImportPanelState::default();
        let snapshot = &bundle.snapshot;
        let controls = snapshot.controls;
        let next = if learning {
            LearningControls::new(!controls.learn_enabled(), controls.use_enabled())
        } else {
            LearningControls::new(controls.learn_enabled(), !controls.use_enabled())
        };
        let data = self.data.clone();
        let model = snapshot.model;
        let scope = self.scope.clone();
        let selection = self.selection;
        let state = snapshot.state_revision;
        self.activity = UserModelActivity::Mutating;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .set_user_model_controls(model, scope, state, next)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.result.is_err() {
                    this.notice_is_error = false;
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn can_update_user_model(&self) -> bool {
        if !model_controls_enabled(
            self.bundle.is_some(),
            self.loading,
            self.failed,
            self.activity,
        ) || !matches!(self.scope, ModelScope::Project(_))
        {
            return false;
        }
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return false;
        };
        if !user_model_update_error_capture_fixture()
            && self
                .data
                .default_route_presentation()
                .disabled_reason
                .is_some()
        {
            return false;
        }
        snapshot.controls.learn_enabled() && snapshot.controls.use_enabled()
    }

    fn update_reason(&self) -> Option<&'static str> {
        if let Some(reason) =
            model_update_state_reason(self.bundle.is_some(), self.loading, self.failed)
        {
            return Some(reason);
        }
        let has_route = user_model_update_error_capture_fixture()
            || self
                .data
                .default_route_presentation()
                .disabled_reason
                .is_none();
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return update_disabled_reason(
                self.activity,
                &self.scope,
                false,
                false,
                UpdateReadiness::Loading,
            );
        };
        update_disabled_reason(
            self.activity,
            &self.scope,
            snapshot.controls.learn_enabled(),
            snapshot.controls.use_enabled(),
            if has_route {
                UpdateReadiness::Ready
            } else {
                UpdateReadiness::MissingRoute
            },
        )
    }

    fn handle_update_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if update_key_action(
            event.keystroke.key.as_str(),
            event.is_held,
            correction_key_chord(event),
            !self.can_update_user_model(),
        ) == UpdateKeyAction::Activate
        {
            window.prevent_default();
            cx.stop_propagation();
            self.update_user_model(cx);
        }
    }

    fn update_user_model(&mut self, cx: &mut Context<Self>) {
        if !self.can_update_user_model() {
            return;
        }
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return;
        };
        let model = snapshot.model;
        let expected_state = snapshot.state_revision;
        let scope = self.scope.clone();
        let selection = self.selection;
        let data = self.data.clone();
        self.activity = UserModelActivity::Updating;
        self.notice = None;
        self.notice_is_error = false;
        cx.notify();
        if user_model_update_error_capture_fixture() {
            self.activity = UserModelActivity::Idle;
            self.notice_is_error = true;
            self.notice = Some(
                "The rebuild task could not finish. Check the project, then try Update now again."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let outcome = data.update_user_model(model, scope, expected_state).await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                this.notice_is_error = outcome.result.is_err();
                this.notice = Some(match outcome.result {
                    Ok(_) => "Updated. Hull will use this from now on.".to_owned(),
                    Err(error) if outcome.task.is_some() => {
                        format!("The rebuild task could not finish. {error} Check the project, then try Update now again.")
                    }
                    Err(error) if error.contains("Check that the project is available") => error,
                    Err(error) => format!("{error} Check the project, then try Update now again."),
                });
                this.reload(cx);
            });
        })
        .detach();
    }

    fn save_correction(
        &mut self,
        episode_id: hull_core::EvidenceEpisodeId,
        cx: &mut Context<Self>,
    ) {
        if self.activity.is_busy() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let Some(original) = bundle
            .evidence
            .episodes
            .iter()
            .find(|episode| episode.id() == episode_id)
            .cloned()
        else {
            return;
        };
        let Some(source) = bundle
            .sources
            .sources
            .iter()
            .find(|source| source.id() == original.source())
            .cloned()
        else {
            self.notice_is_error = false;
            self.notice = Some("This choice's source is no longer available.".into());
            cx.notify();
            return;
        };
        let correction = self.correction_input.read(cx).value().to_string();
        if correction.trim().is_empty() {
            return;
        }
        let why = self.why_input.read(cx).value().to_string();
        let now = hull_core::Timestamp::now();
        let Ok(episode) = EvidenceEpisode::new(EvidenceEpisodeInput {
            id: hull_core::EvidenceEpisodeId::new(),
            source: source.id(),
            source_revision: source.revision().clone(),
            origin_event: None,
            dedup_key: format!("correction-{}", CommandId::new()),
            scope: self.scope.clone(),
            actor: Actor::User,
            trust: EvidenceTrust::ExplicitUser,
            situation: original.situation().to_owned(),
            options: original.options().to_vec(),
            selection_or_correction: correction,
            rationale: (!why.trim().is_empty()).then_some(why),
            supersedes: Some(original.id()),
            occurred_at: Some(now),
            recorded_at: now,
        }) else {
            self.notice_is_error = false;
            self.notice = Some("That correction is too long. Shorten it and try again.".into());
            cx.notify();
            return;
        };
        let input = CorrectUserModelEvidenceInput {
            command_id: CommandId::new(),
            model: bundle.snapshot.model,
            scope: self.scope.clone(),
            expected_state: bundle.snapshot.state_revision,
            source,
            episode,
        };
        let data = self.data.clone();
        let selection = self.selection;
        self.activity = UserModelActivity::Mutating;
        cx.spawn(async move |this, cx| {
            let outcome = data.correct_user_model(input).await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.result.is_ok() {
                    this.show_saved_notice(cx);
                    this.correcting = None;
                    this.pending_list_focus_restore = Some(this.list_focus.clone());
                } else {
                    this.notice_is_error = false;
                    this.notice = Some(
                        "Could not save this correction. Your text is still here. Try again."
                            .into(),
                    );
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn show_saved_notice(&mut self, cx: &mut Context<Self>) {
        self.notice_is_error = false;
        self.notice = Some("Saved. Hull will use it from the next update.".into());
        self.notice_revision = self.notice_revision.wrapping_add(1);
        self.notice_fading_revision = None;
        let notice_revision = self.notice_revision;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_revision != notice_revision
                    || this.notice.as_deref()
                        != Some("Saved. Hull will use it from the next update.")
                {
                    return;
                }
                this.notice_fading_revision = Some(notice_revision);
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_revision == notice_revision
                    && this.notice_fading_revision == Some(notice_revision)
                {
                    this.notice = None;
                    this.notice_is_error = false;
                    this.notice_fading_revision = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn begin_correction(
        &mut self,
        episode: hull_core::EvidenceEpisodeId,
        belief_row: Option<BeliefRowId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_list_focus_restore = None;
        self.correcting = Some(CorrectionTarget {
            episode,
            belief_row: belief_row.clone(),
        });
        self.expanded = Some(episode);
        self.expanded_belief.clone_from(&belief_row);
        if let Some(row) = belief_row {
            self.selected_belief = Some(row);
        }
        self.correction_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.why_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.correction_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn cancel_correction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.correcting.take().is_some() {
            schedule_list_focus_restore(self.list_focus.clone(), window, cx);
            cx.notify();
        }
    }

    fn confirm_forget(&mut self, source: hull_core::ModelSourceId, cx: &mut Context<Self>) {
        if self.activity.is_busy() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let data = self.data.clone();
        let scope = self.scope.clone();
        let model = bundle.snapshot.model;
        let selection = self.selection;
        let state = bundle.snapshot.state_revision;
        self.activity = UserModelActivity::Mutating;
        self.forgetting = None;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .forget_user_model_source(model, scope, state, source)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.result.is_err() {
                    this.notice_is_error = false;
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn belief_rows(&self) -> Vec<BeliefRowId> {
        self.bundle
            .as_ref()
            .and_then(|bundle| bundle.snapshot.active_revision.as_ref())
            .map(|revision| {
                beliefs::DIMENSIONS
                    .into_iter()
                    .flat_map(|dimension| {
                        revision
                            .beliefs()
                            .iter()
                            .filter(move |belief| belief.dimension() == dimension)
                            .map(BeliefRowId::from_belief)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn handle_belief_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.is_held
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
            || self
                .correction_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self.why_input.read(cx).focus_handle(cx).is_focused(window)
            || !self.list_focus.is_focused(window)
        {
            return;
        }
        let beliefs = self.belief_rows();
        let key = event.keystroke.key.to_ascii_lowercase();
        if let Some(source) = self.forgetting {
            window.prevent_default();
            match forget_confirmation_key_action(key.as_str()) {
                ForgetConfirmationKeyAction::Confirm => self.confirm_forget(source, cx),
                ForgetConfirmationKeyAction::Cancel => {
                    self.forgetting = None;
                    cx.notify();
                }
                ForgetConfirmationKeyAction::Ignore => {}
            }
            return;
        }
        if beliefs.is_empty() {
            return;
        }
        match key.as_str() {
            "j" | "down" => {
                self.selected_belief = Some(move_belief_selection(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    false,
                ));
                self.pending_belief_reveal.set(true);
            }
            "k" | "up" => {
                self.selected_belief = Some(move_belief_selection(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    true,
                ));
                self.pending_belief_reveal.set(true);
            }
            "enter" | "space" => {
                self.expanded_belief = toggle_selected_belief_expansion(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    self.expanded_belief.as_ref(),
                );
                self.show_all_evidence = None;
                self.pending_belief_reveal
                    .set(self.expanded_belief.is_some());
            }
            "e" | "c" => {
                if let Some(row) =
                    selected_belief_action(&beliefs, self.selected_belief.as_ref()).cloned()
                    && let Some(id) = row.primary_evidence()
                {
                    self.begin_correction(id, Some(row), window, cx);
                }
            }
            "f" => {
                self.forgetting = self.bundle.as_ref().and_then(|bundle| {
                    selected_belief_source(
                        &beliefs,
                        self.selected_belief.as_ref(),
                        &bundle.evidence.episodes,
                    )
                });
            }
            "escape" => {
                match belief_escape_target(self.correcting.is_some(), self.forgetting.is_some()) {
                    BeliefEscapeTarget::Correction => self.cancel_correction(window, cx),
                    BeliefEscapeTarget::ForgetConfirmation => self.forgetting = None,
                    BeliefEscapeTarget::EvidenceExpansion => {
                        self.expanded = None;
                        self.expanded_belief = None;
                        self.show_all_evidence = None;
                    }
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.notify();
    }

    fn handle_correction_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused_input = self
            .correction_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self.why_input.read(cx).focus_handle(cx).is_focused(window);
        let action = correction_key_action(
            event.keystroke.key.as_str(),
            event.is_held,
            correction_key_chord(event),
            focused_input,
        );
        if action == CorrectionKeyAction::Ignore {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        match action {
            CorrectionKeyAction::Save => {
                if let Some(episode_id) = self.correcting.as_ref().map(|target| target.episode) {
                    self.save_correction(episode_id, cx);
                }
            }
            CorrectionKeyAction::Cancel => self.cancel_correction(window, cx),
            CorrectionKeyAction::Ignore => {}
        }
    }
}

fn reveal_scroll_bounds(bounds: Bounds<Pixels>, handle: &ScrollHandle, window: &Window) {
    let viewport = handle.bounds();
    let inset = px(crate::theme::spacing::XS);
    let viewport_top = viewport.origin.y + inset;
    let viewport_bottom = viewport.origin.y + viewport.size.height;
    let visible_bottom = viewport_bottom - inset;
    let visible_height = visible_bottom - viewport_top;
    let bounds_bottom = bounds.origin.y + bounds.size.height;
    let offset = handle.offset();
    let max_offset = handle.max_offset();
    let target_y = if bounds.size.height > visible_height {
        // An expanded belief can be taller than the viewport. Keep its header
        // visible rather than aligning the bottom and scrolling the header away.
        offset.y + viewport_top - bounds.origin.y
    } else if bounds.origin.y < viewport_top {
        offset.y + viewport_top - bounds.origin.y
    } else if bounds_bottom > visible_bottom {
        offset.y + visible_bottom - bounds_bottom
    } else {
        return;
    };
    let target_y = target_y.clamp(-max_offset.y, px(0.));
    if target_y != offset.y {
        handle.set_offset(point(offset.x, target_y));
        window.request_animation_frame();
    }
}
