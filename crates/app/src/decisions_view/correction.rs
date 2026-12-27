//! Explicit user corrections to already-automatic decisions.
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::runtime_data::user_model::ProfileChangeError;
use crate::theme::ActiveHullTheme as _;
use gpui_component::input::Textarea;
use gpui_kit::TestSupportExt;
use hull_core::USER_PROFILE_MAX_BYTES;
use hull_core::user_profile::{UserCorrection, UserCorrectionOutcome};

pub(super) fn answer_text(
    request: &hull_core::DecisionRequest,
    answer: &DecisionAnswer,
) -> Option<String> {
    let option = request
        .response_options
        .iter()
        .find(|option| option.id == answer.selected_option);
    // What the user typed or picked, in their words. A question asked without options still
    // records a typed answer.
    Some(match &answer.payload {
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(value),
        } => {
            option
                .filter(|option| {
                    option.constraints.iter().any(|constraint| {
                        matches!(constraint, DecisionConstraint::AllowedValues(values)
                            if values.iter().any(|allowed| matches!(allowed, DecisionValue::Text(text) if text == value)))
                    })
                })
                .map_or_else(|| value.clone(), |option| option.label.clone())
        }
        DecisionResponsePayload::Approve => "Approved".to_owned(),
        DecisionResponsePayload::Reject { reason } => reason.as_ref().map_or_else(
            || "Rejected".to_owned(),
            |reason| format!("Rejected: {reason}"),
        ),
        DecisionResponsePayload::Defer { until } => until.map_or_else(
            || "Deferred".to_owned(),
            |time| format!("Deferred until {time}"),
        ),
        DecisionResponsePayload::ResolveBlock { answer } => answer.clone(),
    })
}

pub(super) struct CorrectionState {
    pub(super) decision: DecisionId,
    pub(super) editor: Entity<TextareaState>,
    revision: Option<u64>,
    status: Option<&'static str>,
    status_error: bool,
    retryable: bool,
    record_group: FocusHandle,
    task: Option<Task<()>>,
    submitting: bool,
    _editor_observer: Subscription,
}

impl DecisionsView {
    pub(super) fn clear_correction(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.correction.take() {
            self.correction_drafts
                .insert(state.decision, state.editor.read(cx).value().to_string());
        }
    }

    pub(super) fn start_correction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(decision) = self
            .recorded_answer
            .as_ref()
            .filter(|(_, answer)| matches!(answer.origin, AnswerOrigin::Automatic { .. }))
            .map(|(decision, _)| *decision)
            .filter(|decision| self.state.selected == Some(*decision) && self.correction.is_none())
        else {
            return;
        };
        let editor =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("Write your correction"));
        if let Some(draft) = self.correction_drafts.get(&decision) {
            editor.update(cx, |editor, cx| editor.set_value(draft, window, cx));
        }
        let observer = cx.observe(&editor, move |this, editor, cx| {
            this.correction_drafts
                .insert(decision, editor.read(cx).value().to_string());
            cx.notify();
        });
        editor.read(cx).focus_handle(cx).focus(window, cx);
        self.correction = Some(CorrectionState {
            decision,
            editor,
            revision: None,
            status: Some("Checking learning settings…"),
            status_error: false,
            retryable: false,
            record_group: cx.focus_handle(),
            task: None,
            submitting: false,
            _editor_observer: observer,
        });
        let data = self.data.clone();
        let task = cx.spawn(async move |this, cx| {
            let profile = data.load_user_profile().await;
            this.update(cx, |this, cx| {
                let Some(state) = this
                    .correction
                    .as_mut()
                    .filter(|state| state.decision == decision)
                else {
                    return;
                };
                state.task = None;
                state.status_error = profile.is_err();
                state.retryable = profile.as_ref().map_or(true, |profile| !profile.learning_enabled);
                state.status = match profile {
                    Ok(profile) if profile.learning_enabled => {
                        state.revision = Some(profile.revision);
                        None
                    }
                    Ok(_) => Some("Learning is off. Enable it in Settings > Learned, then retry this correction."),
                    Err(_) => Some("Could not check learning settings. Retry this correction."),
                };
                cx.notify();
            })
            .ok();
        });
        if let Some(state) = self.correction.as_mut() {
            state.task = Some(task);
        }
        cx.notify();
    }

    fn retry_correction(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.correction.as_ref() else {
            return;
        };
        let decision = state.decision;
        let text = state.editor.read(cx).value().to_owned();
        let Some(snapshot) = self
            .state
            .selected()
            .filter(|snapshot| snapshot.request.id == decision)
        else {
            return;
        };
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = match data.load_user_profile().await {
                Ok(profile) if profile.learning_enabled => data.record_user_correction(projects, project, UserCorrection { decision, profile_revision: profile.revision, text: text.to_string() }).await,
                Ok(_) => Ok(UserCorrectionOutcome::LearningPaused),
                Err(_) => Err(ProfileChangeError::Runtime),
            };
            this.update(cx, |this, cx| {
                let Some(state) = this.correction.as_mut().filter(|state| state.decision == decision) else { return; };
                state.task = None;
                state.submitting = false;
                state.status_error = matches!(&result, Err(_) | Ok(UserCorrectionOutcome::InsufficientSpace));
                state.retryable = matches!(&result, Err(ProfileChangeError::RevisionConflict) | Ok(UserCorrectionOutcome::LearningPaused));
                state.status = Some(match result {
                    Ok(UserCorrectionOutcome::Recorded) => { state.revision = None; "Correction saved as Learned evidence. The profile may update later." }
                    Ok(UserCorrectionOutcome::LearningPaused) => { state.revision = None; "Not recorded: learning is off. Enable it in Settings > Learned, then retry this correction." }
                    Ok(UserCorrectionOutcome::InsufficientSpace) => "Not recorded: there is not enough space in Learned. Existing evidence was kept.",
                    Err(ProfileChangeError::RevisionConflict) => { state.revision = None; "The profile changed again. Retry this correction." },
                    Err(_) => { state.revision = None; "Could not confirm whether the correction was saved. It was not retried." },
                });
                cx.notify();
            }).ok();
        });
        if let Some(state) = self.correction.as_mut() {
            state.revision = None;
            state.task = Some(task);
            state.submitting = true;
            state.status = Some("Recording correction…");
            state.status_error = false;
        }
        cx.notify();
    }

    fn submit_correction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.correction.as_ref() else {
            return;
        };
        let Some(revision) = state.revision else {
            return;
        };
        let text = state.editor.read(cx).value().to_string();
        if state.task.is_some() || text.trim().is_empty() || text.len() > USER_PROFILE_MAX_BYTES {
            return;
        }
        let decision = state.decision;
        if state.record_group.contains_focused(window, cx) {
            self.detail_focus_handle.focus(window, cx);
        }
        let Some(snapshot) = self
            .state
            .selected()
            .filter(|snapshot| snapshot.request.id == decision)
        else {
            return;
        };
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        let correction = UserCorrection {
            decision,
            profile_revision: revision,
            text,
        };
        let task = cx.spawn(async move |this, cx| {
            let result = data.record_user_correction(projects, project, correction).await;
            this.update(cx, |this, cx| {
                let Some(state) = this.correction.as_mut().filter(|state| state.decision == decision) else { return };
                state.task = None;
                state.submitting = false;
                state.status_error = matches!(&result, Err(_) | Ok(UserCorrectionOutcome::InsufficientSpace));
                state.retryable = matches!(&result, Err(ProfileChangeError::RevisionConflict) | Ok(UserCorrectionOutcome::LearningPaused));
                state.status = Some(match result {
                    Ok(UserCorrectionOutcome::Recorded) => { state.revision = None; "Correction saved as Learned evidence. The profile may update later." }
                    Ok(UserCorrectionOutcome::LearningPaused) => { state.revision = None; "Not recorded: learning is off. Enable it in Settings > Learned, then retry this correction." }
                    Ok(UserCorrectionOutcome::InsufficientSpace) => "Not recorded: there is not enough space in Learned. Existing evidence was kept.",
                    Err(ProfileChangeError::RevisionConflict) => { state.revision = None; "The profile changed. Retry this correction." },
                    Err(_) => { state.revision = None; "Could not confirm whether the correction was saved. It was not retried." },
                });
                cx.notify();
            }).ok();
        });
        if let Some(state) = self.correction.as_mut() {
            state.task = Some(task);
            state.submitting = true;
            state.status_error = false;
            state.retryable = false;
            state.status = Some("Recording correction…");
        }
        cx.notify();
    }

    pub(super) fn render_correction(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (decision, answer) = self.recorded_answer.as_ref().filter(|(_, answer)| {
            !self.inline && matches!(answer.origin, AnswerOrigin::Automatic { .. })
        })?;
        let snapshot = self
            .state
            .selected()
            .filter(|snapshot| snapshot.request.id == *decision)?;
        answer_text(&snapshot.request, answer)?;
        let mut panel = div().w_full().flex().flex_col().gap(px(spacing::XS));
        if let Some(state) = self
            .correction
            .as_ref()
            .filter(|state| state.decision == *decision)
        {
            panel = panel.child(self.render_correction_editor(state, cx));
        } else {
            panel = panel.child(
                div().flex().child(
                    action_button(
                        "start-user-correction",
                        ActionVariant::Default,
                        ActionSize::Small,
                    )
                    .label("Correct this answer")
                    .on_click(cx.listener(|this, _, window, cx| this.start_correction(window, cx))),
                ),
            );
        }
        Some(panel.into_any_element())
    }

    fn render_correction_editor(
        &self,
        state: &CorrectionState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let value = state.editor.read(cx).value();
        let invalid = value.trim().is_empty() || value.len() > USER_PROFILE_MAX_BYTES;
        div().flex().flex_col().gap(px(spacing::XS))
            .child(div().capture_action(|_: &gpui_component::input::IndentInline, window, cx| {
                window.focus_next(cx);
                window.prevent_default();
                cx.stop_propagation();
            }).capture_action(|_: &gpui_component::input::OutdentInline, window, cx| {
                window.focus_prev(cx);
                window.prevent_default();
                cx.stop_propagation();
            }).child(Textarea::new(&state.editor).aria_label("Correction").disabled(state.submitting).h(px(INBOX_ANSWER_INPUT_HEIGHT))))
            .child(div().text_size(px(META_SIZE)).text_color(theme.text_muted).child("The question, automatic answer and your correction are saved as Learned evidence. They must fit without removing existing evidence. The answer is not changed or rerun."))
            .when(value.len() > USER_PROFILE_MAX_BYTES, |panel| panel.child(
                div().text_color(theme.status_error).child("This correction exceeds the total Learned storage budget.")
            ))
            .when_some(state.status, |panel, status| panel.child(div().id("correction-status").role(gpui::Role::Status).aria_label(status).text_color(if state.status_error { theme.status_error } else { theme.text_muted }).child(status).test_support()))
            .child(div().flex().gap(px(spacing::XS))
                .child(div().track_focus(&state.record_group).tab_stop(false).child(action_button("record-user-correction", ActionVariant::Default, ActionSize::Small).label("Record correction")
                    .disabled(invalid || state.revision.is_none() || state.task.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.submit_correction(window, cx)))))
                .child(action_button("close-user-correction", ActionVariant::Default, ActionSize::Small).label("Close")
                    .disabled(state.task.is_some())
                    .on_click(cx.listener(|this, _, window, cx| { this.clear_correction(cx); this.detail_focus_handle.focus(window, cx); cx.notify(); }))))
                .when(state.retryable, |actions| actions.child(
                    action_button("retry-user-correction", ActionVariant::Default, ActionSize::Small).label("Retry")
                        .disabled(state.task.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.retry_correction(cx)))
                ))
    }
}
