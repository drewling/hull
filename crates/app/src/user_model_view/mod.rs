//! What Hull has learned about how the owner decides: beliefs per dimension,
//! the answers behind them, and the controls to correct, forget or rebuild.
//!
//! `actions`, `corrections`, and `navigation` hold the view's stateful actions.
//! `interaction` holds pure key and selection rules, `render` the page frame,
//! and `beliefs` and `evidence` the two lists.

mod actions;
mod beliefs;
mod corrections;
mod evidence;
mod interaction;
mod navigation;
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
            // them when it moves to or from Retry.
            list_focus: cx.focus_handle().tab_stop(true),
            scope_focus: cx.focus_handle().tab_stop(true),
            learn_focus: cx.focus_handle().tab_stop(true),
            suggest_focus: cx.focus_handle().tab_stop(true),
            update_focus: cx.focus_handle().tab_stop(true),
            selected_belief: None,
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

    fn reload(&mut self, cx: &mut Context<Self>) {
        let selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.selection = selection;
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
