//! Inbox answers: choosing, submitting, retrying and the pure payload rules behind them.
use super::{
    Actor, AnswerOrigin, AnswerSubmissionError, CommandId, Context, DecisionAnswer,
    DecisionConstraint, DecisionOptionId, DecisionResponseKind, DecisionResponsePayload,
    DecisionValue, DecisionsView, InboxCountInvalidated, Instant, ProjectLoadError,
    continuation_wake, detail,
};
use hull_runtime::AnswerDecisionInput;

use crate::{
    composer_pill::Listener,
    dictation::{Dictation, hold_to_talk_enabled},
    keymap::{self, ActionId, KeymapState},
    voice_controls::{
        VoiceControlHandlers, VoiceControlProps, VoiceControlState, render_voice_controls,
    },
};
use gpui::prelude::FluentBuilder as _;
use gpui::{ClickEvent, IntoElement as _, ParentElement as _, Styled as _, div};
use std::rc::Rc;

pub(super) const CHOOSE_ANSWER_HINT: &str = "Choose an answer";
pub(super) const ANSWER_CHECKING_STATUS: &str = "Checking answer…";
const ANSWER_FAILURE_STATUS: &str = "Something went wrong.";

impl DecisionsView {
    pub(super) fn cancel_answer_recording(&mut self, cx: &mut Context<Self>) {
        self.dictation
            .update(cx, |dictation, cx| dictation.cancel(cx));
    }

    pub(super) fn render_answer_voice_controls(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl gpui::IntoElement {
        let dictation = self.dictation.clone();
        let voice = |act: fn(&mut Dictation, &mut gpui::Window, &mut Context<Dictation>)| {
            let dictation = dictation.clone();
            Rc::new(
                move |_: &ClickEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
                    dictation.update(cx, |dictation, cx| act(dictation, window, cx));
                },
            ) as Listener
        };
        let handlers = VoiceControlHandlers {
            record: Some(voice(|dictation, _, cx| dictation.begin(cx))),
            stop: Some(voice(|dictation, _, cx| dictation.stop(cx))),
            cancel: Some(voice(|dictation, _, cx| dictation.cancel(cx))),
            discard: Some(voice(Dictation::discard)),
            hold_press: hold_to_talk_enabled(cx)
                .then(|| voice(|dictation, _, cx| dictation.hold_press(cx))),
            hold_release: Some(voice(|dictation, _, cx| dictation.hold_button_release(cx))),
        };
        let can_record = self.state.can_answer() && self.editor_decision == self.state.selected;
        let state = self.dictation.read(cx).control_state(cx);
        let status = match state {
            VoiceControlState::Draft | VoiceControlState::DraftEdited => Some(
                "Transcript added to the editable answer. Review it before answering.".to_owned(),
            ),
            _ => self.dictation.read(cx).status_line(cx),
        };
        let shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::Dictate, keymap));
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .when(
                self.state.selected_has_pending_answer() && self.state.answer_in_flight,
                |controls| controls.opacity(crate::theme::INBOX_PENDING_VOICE_OPACITY),
            )
            .child(
                render_voice_controls(&VoiceControlProps {
                    id_prefix: "inbox",
                    state,
                    status,
                    disabled_reason: (!can_record)
                        .then(|| "Voice input is unavailable for this question".to_owned()),
                    shortcut,
                    handlers: &handlers,
                    record_enabled: can_record && !self.dictation.read(cx).model_missing(),
                    interactions_disabled: !can_record,
                    focus_handles: None,
                    action_focus: Some(&self.voice_focus_handle),
                    stop_focus: Some(&self.voice_stop_focus_handle),
                    cx,
                    window: Some(window),
                })
                .unwrap_or_else(|| div().into_any_element()),
            )
    }

    pub(super) fn choose(
        &mut self,
        option: DecisionOptionId,
        payload: DecisionResponsePayload,
        cx: &mut Context<Self>,
    ) {
        if !self.state.can_answer() {
            return;
        }
        let Some(selected) = self.state.selected() else {
            return;
        };
        let continuation_wake = continuation_wake(
            &payload,
            selected.blocker_pin.is_some()
                || matches!(
                    selected.source,
                    Some(hull_core::DecisionSource::ToolCall { .. })
                ),
        );
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: selected.request.id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option,
                payload,
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake,
        };
        self.begin_submission(input, cx);
    }

    pub(super) fn answer_manual_draft(&mut self, cx: &mut Context<Self>) {
        if self.state.draft.trim().is_empty() {
            self.answer_selected_choice(cx);
            return;
        }
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some((option, payload)) = manual_answer_payload(&snapshot.request, &self.state.draft)
        else {
            self.state.answer_status =
                Some("Add an answer or choose an option before accepting this question.".into());
            cx.notify();
            return;
        };
        self.choose(option, payload, cx);
    }

    pub(super) fn answer_footer(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_answer() {
            return;
        }
        if self.selected_answer_choice().is_some() {
            self.answer_selected_choice(cx);
        } else {
            self.answer_manual_draft(cx);
        }
    }

    pub(super) fn answer_selected_choice(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_answer() {
            return;
        }
        let Some((option, payload)) = self.selected_answer_choice() else {
            self.state.answer_status = Some(CHOOSE_ANSWER_HINT.into());
            cx.notify();
            return;
        };
        self.choose(option, payload, cx);
    }

    pub(super) fn selected_answer_choice(
        &self,
    ) -> Option<(DecisionOptionId, DecisionResponsePayload)> {
        let snapshot = self.state.selected()?;
        let (decision, index) = self.choice_selection?;
        if decision != snapshot.request.id {
            return None;
        }
        let choices = detail::answer_choices(&snapshot.request, "");
        choices
            .get(index)
            .map(|(option, payload, _)| (*option, payload.clone()))
    }

    pub(super) fn begin_submission(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        if self.state.begin_answer(input.clone()) {
            if let Some(snapshot) = self.state.selected() {
                self.submitted_decisions
                    .insert(snapshot.request.id, snapshot.request.scope.project());
            }
            self.submit(input, cx);
        } else {
            self.state.error =
                Some("Check the answer against this question's limits. Your draft is kept.".into());
            cx.notify();
        }
    }

    pub(super) fn finish_successful_answer(&mut self, command: CommandId, cx: &mut Context<Self>) {
        let finished = self.state.finish_answer(command);
        let scope_changed = self.take_pending_scope_reload();
        if finished && !scope_changed {
            self.notices
                .confirm_action("Answer recorded", Instant::now());
        }
        cx.emit(InboxCountInvalidated);
        self.reload_after_answer(cx);
    }

    pub(super) fn submit(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        let command = input.answer.command;
        let data = self.data.clone();
        self.answer_task = Some(cx.spawn(async move |this, cx| {
            let result = data.answer_decision(input).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.finish_successful_answer(command, cx);
                    }
                    Err(AnswerSubmissionError::Rejected(reason)) => {
                        let finished = this.state.finish_rejected_answer(command, reason);
                        this.take_pending_scope_reload();
                        if finished {
                            this.reload_after_answer(cx);
                        }
                    }
                    Err(AnswerSubmissionError::RetrySameCommand(error)) => {
                        this.state
                            .finish_answer_with_status(command, ANSWER_FAILURE_STATUS.to_owned());
                        let scope_reload = this.take_pending_scope_reload();
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = super::InboxStatus::Disconnected;
                        } else if scope_reload || !this.inline {
                            this.reload(false, cx);
                        }
                    }
                }
                this.refresh_pending_inline_answer(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        if self.state.answer_in_flight {
            return;
        }
        if self.state.can_retry_answer() {
            let Some(previous) = self.state.selected().cloned() else {
                return;
            };
            let Some(command) = self
                .state
                .pending_answer
                .as_ref()
                .map(|pending| pending.answer.command)
            else {
                return;
            };
            let decision = previous.request.id;
            // Re-read before reusing the pending command; an Answered row is never resent.
            let Some(request) = self.state.begin_reconciliation(decision) else {
                return;
            };
            self.state.answer_in_flight = true;
            self.state.answer_status = Some(ANSWER_CHECKING_STATUS.into());
            let projects = if self
                .direct_decision_target
                .is_some_and(|(_, target)| target == decision)
            {
                self.direct_decision_projects.clone()
            } else {
                self.state.authorized_projects.clone()
            };
            let data = self.data.clone();
            self.answer_task = Some(cx.spawn(async move |this, cx| {
                let result = data
                    .load_decision_snapshot(projects, previous.request.scope.project(), decision)
                    .await;
                this.update(cx, |this, cx| {
                    this.finish_retry_check(&previous, request, command, result, cx);
                })
                .ok();
            }));
        } else if let Some((project, decision)) =
            self.direct_decision_target.filter(|(_, decision)| {
                self.state.selected == Some(*decision)
                    && self.state.direct_detail_id() == Some(*decision)
            })
        {
            self.load_direct_decision(project, decision, cx);
        } else {
            self.reload(false, cx);
        }
        cx.notify();
    }

    fn finish_retry_check(
        &mut self,
        previous: &hull_core::DecisionSnapshot,
        request: CommandId,
        command: CommandId,
        result: Result<Option<hull_core::DecisionRecord>, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        let Ok(current) = result else {
            self.fail_retry_check(previous.request.id, request, command, cx);
            return;
        };
        self.state.answer_in_flight = false;
        let reconciliation = Ok(current.as_ref().map(|record| record.snapshot.clone()));
        if !self
            .state
            .finish_reconciliation(previous.request.id, request, reconciliation)
        {
            self.fail_retry_check(previous.request.id, request, command, cx);
            return;
        }
        self.finish_retry_check_result(previous, command, current, cx);
        self.refresh_pending_inline_answer(cx);
        cx.notify();
    }

    fn fail_retry_check(
        &mut self,
        decision: hull_core::DecisionId,
        request: CommandId,
        command: CommandId,
        cx: &mut Context<Self>,
    ) {
        if !self.state.finish_retry_check_failed(
            decision,
            request,
            command,
            ANSWER_FAILURE_STATUS.to_owned(),
        ) {
            self.state
                .finish_answer_with_status(command, ANSWER_FAILURE_STATUS.to_owned());
        }
        self.refresh_pending_inline_answer(cx);
        cx.notify();
    }

    fn finish_retry_check_result(
        &mut self,
        previous: &hull_core::DecisionSnapshot,
        command: CommandId,
        current: Option<hull_core::DecisionRecord>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = current else {
            self.state.cancel_pending_answer(
                command,
                "This question is no longer available. Your draft is kept.".into(),
            );
            cx.emit(InboxCountInvalidated);
            self.reload_after_answer(cx);
            return;
        };
        let unchanged = previous.request == current.snapshot.request
            && previous.blocker_pin == current.snapshot.blocker_pin
            && previous.source == current.snapshot.source;
        let answer_matches_pending = current
            .answer
            .as_ref()
            .zip(self.state.pending_answer.as_ref())
            .is_some_and(|(answer, pending)| answer == &pending.answer);
        match current.snapshot.request.state {
            hull_core::DecisionState::Answered if answer_matches_pending => {
                self.finish_successful_answer(command, cx);
            }
            hull_core::DecisionState::Answered => {
                self.state.cancel_pending_answer(
                    command,
                    "This question was answered elsewhere. Your draft is kept.".into(),
                );
                cx.emit(InboxCountInvalidated);
                self.reload_after_answer(cx);
            }
            hull_core::DecisionState::Open if unchanged => {
                self.state.answer_in_flight = false;
                if let Some(input) = self.state.retry_answer() {
                    self.submit(input, cx);
                } else {
                    self.state
                        .finish_answer_with_status(command, ANSWER_FAILURE_STATUS.to_owned());
                }
            }
            hull_core::DecisionState::Open => {
                self.state.cancel_pending_answer(
                    command,
                    "This question changed. Review it before answering again. Your draft is kept."
                        .into(),
                );
                self.reload_after_answer(cx);
            }
            hull_core::DecisionState::Cancelled => {
                self.state.cancel_pending_answer(
                    command,
                    "This question is no longer open. Your draft is kept.".into(),
                );
                cx.emit(InboxCountInvalidated);
                self.reload_after_answer(cx);
            }
        }
    }

    pub(super) fn reload_after_answer(&mut self, cx: &mut Context<Self>) {
        if !self.inline {
            self.reload(false, cx);
        }
        if let Some((project, decision)) = self.direct_decision_target.filter(|(_, decision)| {
            self.state.selected == Some(*decision)
                && self.state.direct_detail_id() == Some(*decision)
        }) {
            self.load_direct_decision(project, decision, cx);
        }
    }
}

pub(super) fn option_payloads(
    option: &hull_core::DecisionOption,
    draft: &str,
) -> Vec<DecisionResponsePayload> {
    match option.response {
        DecisionResponseKind::Choose => {
            let allowed = option.constraints.iter().find_map(|c| {
                if let DecisionConstraint::AllowedValues(values) = c {
                    Some(values.clone())
                } else {
                    None
                }
            });
            allowed
                .unwrap_or_else(|| {
                    vec![DecisionValue::Text(if draft.is_empty() {
                        option.label.clone()
                    } else {
                        draft.to_owned()
                    })]
                })
                .into_iter()
                .map(|value| DecisionResponsePayload::Choose { value })
                .collect()
        }
        DecisionResponseKind::Approve => vec![DecisionResponsePayload::Approve],
        DecisionResponseKind::Reject => vec![DecisionResponsePayload::Reject {
            reason: (!draft.trim().is_empty()).then(|| draft.to_owned()),
        }],
        DecisionResponseKind::Defer => vec![DecisionResponsePayload::Defer { until: None }],
        DecisionResponseKind::ResolveBlock if !draft.trim().is_empty() => {
            vec![DecisionResponsePayload::ResolveBlock {
                answer: draft.to_owned(),
            }]
        }
        DecisionResponseKind::ResolveBlock => Vec::new(),
    }
}

pub(super) fn footer_can_answer(
    request: &hull_core::DecisionRequest,
    draft: &str,
    choice_selected: bool,
) -> bool {
    if choice_selected {
        return true;
    }
    manual_answer_payload(request, draft).is_some()
}

pub(super) fn manual_answer_payload(
    request: &hull_core::DecisionRequest,
    draft: &str,
) -> Option<(DecisionOptionId, DecisionResponsePayload)> {
    detail::answer_choices(request, draft)
        .into_iter()
        .find_map(|(option, payload, _)| {
            let is_manual = match &payload {
                DecisionResponsePayload::Reject { reason } => reason.is_some(),
                DecisionResponsePayload::ResolveBlock { answer } => !answer.trim().is_empty(),
                DecisionResponsePayload::Choose { value } => {
                    matches!(value, DecisionValue::Text(text) if text == draft)
                }
                _ => false,
            };
            is_manual.then_some((option, payload))
        })
}

pub(super) fn default_accept_payload(
    option: &hull_core::DecisionOption,
    draft: &str,
) -> Option<DecisionResponsePayload> {
    match option.response {
        DecisionResponseKind::Approve => Some(DecisionResponsePayload::Approve),
        DecisionResponseKind::Reject => Some(DecisionResponsePayload::Reject {
            reason: (!draft.trim().is_empty()).then(|| draft.to_owned()),
        }),
        DecisionResponseKind::Defer => Some(DecisionResponsePayload::Defer { until: None }),
        DecisionResponseKind::ResolveBlock if !draft.trim().is_empty() => {
            Some(DecisionResponsePayload::ResolveBlock {
                answer: draft.to_owned(),
            })
        }
        DecisionResponseKind::Choose => option.constraints.iter().find_map(|constraint| {
            if let DecisionConstraint::AllowedValues(values) = constraint
                && values.len() == 1
            {
                Some(DecisionResponsePayload::Choose {
                    value: values[0].clone(),
                })
            } else {
                None
            }
        }),
        DecisionResponseKind::ResolveBlock => None,
    }
}
