//! Inbox answers: choosing, submitting, retrying and the pure payload rules behind them.
use super::{
    Actor, AnswerOrigin, AnswerSubmissionError, CommandId, Context, DecisionAnswer,
    DecisionConstraint, DecisionOptionId, DecisionResponseKind, DecisionResponsePayload,
    DecisionValue, DecisionsView, InboxCountInvalidated, ProjectLoadError, continuation_wake,
    detail,
};
use hull_core::AnswerDecisionInput;

use crate::{
    composer_pill::Listener,
    dictation::{Dictation, hold_to_talk_enabled},
    keymap::{self, ActionId, KeymapState},
    voice_controls::{
        VoiceControlHandlers, VoiceControlProps, VoiceControlState, render_voice_controls,
    },
};
use gpui::prelude::FluentBuilder as _;
use gpui::{AppContext as _, ClickEvent, IntoElement as _, ParentElement as _, Styled as _, div};
use std::rc::Rc;

const INBOX_PENDING_VOICE_OPACITY: f32 = 0.45;

pub(super) const CHOOSE_ANSWER_HINT: &str = "Choose an answer";
pub(super) const ANSWER_FAILURE_STATUS: &str = "Couldn’t send your answer.";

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
        let confirmed_missing = self.dictation.read(cx).model_confirmed_missing();
        let record: Listener = if confirmed_missing {
            Rc::new(|_, window, cx| {
                window.dispatch_action(Box::new(crate::keymap::OpenVoiceSettings), cx);
            })
        } else {
            voice(|dictation, _, cx| dictation.begin(cx))
        };
        let handlers = VoiceControlHandlers {
            record: Some(record),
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
                |controls| controls.opacity(INBOX_PENDING_VOICE_OPACITY),
            )
            .child(
                render_voice_controls(&VoiceControlProps {
                    id_prefix: "inbox",
                    state,
                    status,
                    disabled_reason: if !can_record {
                        Some("Voice input is unavailable for this question".to_owned())
                    } else if confirmed_missing {
                        Some(crate::voice_controls::MODEL_MISSING_MESSAGE.to_owned())
                    } else if self.dictation.read(cx).model_missing() {
                        Some("Voice model is unavailable.".to_owned())
                    } else {
                        None
                    },
                    shortcut,
                    handlers: &handlers,
                    record_enabled: can_record && !self.dictation.read(cx).model_missing(),
                    model_missing: confirmed_missing,
                    interactions_disabled: !can_record,
                    focus_handles: None,
                    action_focus: Some(&self.voice_focus_handle),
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
            self.schedule_detail_toast(cx);
            if let Some(snapshot) = self.state.selected() {
                self.submitted_decisions
                    .insert(snapshot.request.id, snapshot.request.scope.project());
            }
            self.submit(input, false, cx);
        } else {
            self.state.error =
                Some("Check the answer against this question's limits. Your draft is kept.".into());
            cx.notify();
        }
    }

    pub(super) fn finish_successful_answer(
        &mut self,
        command: CommandId,
        cx: &mut Context<Self>,
    ) -> bool {
        let finished = self.state.finish_answer(command);
        let scope_changed = self.take_pending_scope_reload();
        cx.emit(InboxCountInvalidated);
        self.reload_after_answer(cx);
        finished && !scope_changed && !self.inline
    }

    pub(super) fn submit(
        &mut self,
        input: AnswerDecisionInput,
        retrying: bool,
        cx: &mut Context<Self>,
    ) {
        let command = input.answer.command;
        let data = self.data.clone();
        let window_handle = self.window_handle;
        let confirmation = self.state.selected().map(|snapshot| {
            let request = &snapshot.request;
            let requester = super::seat_name(
                request.scope.project(),
                request.origin.requester,
                &self.state.seat_names,
            );
            format!("Answer sent to {requester}")
        });
        self.answer_task = Some(cx.spawn(async move |this, cx| {
            let result = data.answer_decision(input).await;
            let retryable = matches!(&result, Err(AnswerSubmissionError::RetrySameCommand(_)));
            // The view or window may already be closed.
            let applied = this.update(cx, |this, cx| {
                let mut confirmed = false;
                match result {
                    Ok(()) => {
                        confirmed = this.finish_successful_answer(command, cx);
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
                this.schedule_detail_toast(cx);
                cx.notify();
                (this.state.can_retry_answer(), confirmed)
            });
            if let (Some(confirmation), Ok((_, true))) = (confirmation, &applied) {
                cx.update_window(window_handle, |_, window, cx| {
                    use crate::toast_stack::ToastWindowExt as _;
                    window.push_toast(
                        crate::toast_stack::Notice::default()
                            .id1::<DecisionsView>("answer-recorded")
                            .message(confirmation),
                        cx,
                    );
                })
                .ok();
            }
            if !retryable && retrying {
                cx.update_window(window_handle, |_, window, cx| {
                    use crate::toast_stack::ToastWindowExt as _;
                    window.remove_toast1::<DecisionsView>(ANSWER_FAILURE_STATUS, cx);
                })
                .ok();
            }
            if retryable && matches!(applied, Ok((true, _))) {
                cx.update_window(window_handle, |_, window, cx| {
                    super::retry_toast(
                        window,
                        cx,
                        this.clone(),
                        ANSWER_FAILURE_STATUS,
                        move |view, _, cx| {
                            if view.state.can_retry_answer()
                                && view
                                    .state
                                    .pending_answer
                                    .as_ref()
                                    .is_some_and(|pending| pending.answer.command == command)
                            {
                                view.retry(cx);
                            }
                        },
                    );
                })
                .ok();
            }
        }));
        cx.notify();
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        if self.state.answer_in_flight {
            return;
        }
        if let Some(input) = self.state.retry_answer() {
            self.submit(input, true, cx);
        } else if let Some(error) = self.detail_read_error.clone() {
            let target = (
                self.project_scope,
                self.state.selected,
                self.direct_decision_target,
            );
            self.retry_detail_read(target, &error, self.detail_read_dismissed, cx);
        } else {
            self.retry_read(cx);
        }
    }

    pub(super) fn retry_read(&mut self, cx: &mut Context<Self>) {
        if self.state.answer_in_flight || self.state.can_retry_answer() {
            return;
        }
        if let Some((project, decision)) = self.direct_decision_target.filter(|(_, decision)| {
            self.state.selected == Some(*decision)
                && self.state.direct_detail_id() == Some(*decision)
        }) {
            self.load_direct_decision(project, decision, cx);
        } else {
            self.reload(false, cx);
        }
        cx.notify();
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
    if request.response_options.is_empty() {
        return (!draft.trim().is_empty()).then(|| {
            (
                hull_core::workflows::decision::open_text_option_id(request.id),
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(draft.to_owned()),
                },
            )
        });
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_question_requires_a_typed_answer() {
        let (mut snapshot, _) = crate::decisions::test_support::fixture();
        snapshot.request.response_options.clear();
        assert!(!footer_can_answer(&snapshot.request, "", false));
        let (option, payload) =
            manual_answer_payload(&snapshot.request, "Tuesday").expect("typed answer is accepted");
        assert_eq!(
            option,
            hull_core::workflows::decision::open_text_option_id(snapshot.request.id)
        );
        assert_eq!(
            payload,
            DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Tuesday".into())
            }
        );
    }
}
