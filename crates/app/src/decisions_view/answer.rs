//! Inbox answers: choosing, submitting, retrying and the pure payload rules behind them.
use super::{
    Actor, AnswerDecisionInput, AnswerOrigin, AnswerSubmissionError, CommandId,
    ConfirmationButtonFocus, ConfirmationFocusState, Context, DecisionAnswer, DecisionConstraint,
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue, DecisionsView,
    InboxCountInvalidated, InboxStatus, Instant, ManualAnswerLearningStatus, ProjectLoadError,
    continuation_wake, detail, requires_answer_confirmation, retry_answer_status,
};

pub(super) const CHOOSE_ANSWER_HINT: &str = "Choose an answer";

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
        use crate::{
            composer_pill::Listener,
            dictation::{Dictation, hold_to_talk_enabled},
            keymap::{self, ActionId, KeymapState},
            voice_controls::{
                RecordingCancelVisibility, VoiceControlHandlers, VoiceControlPreview,
                VoiceControlProps, VoiceControlState, VoiceStatusSource, render_voice_controls,
            },
        };
        use gpui::{ClickEvent, IntoElement as _, ParentElement as _, Styled as _, div};
        use std::rc::Rc;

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
        div().flex().items_center().flex_shrink_0().child(
            render_voice_controls(&VoiceControlProps {
                id_prefix: "inbox",
                state,
                preview: VoiceControlPreview::Live,
                status_source: VoiceStatusSource::Fixture,
                recording_cancel_visibility: RecordingCancelVisibility::Visible,
                status,
                new_work_recording_presentation: false,
                disabled_reason: (!can_record)
                    .then(|| "Voice input is unavailable for this question".to_owned()),
                shortcut,
                handlers: &handlers,
                record_enabled: can_record && !self.dictation.read(cx).model_missing(),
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
        confirmed: bool,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.state.selected() else {
            return;
        };
        let continuation_wake = continuation_wake(
            &payload,
            selected.blocker_pin.is_some()
                || (selected.source_run.is_some() && selected.request.origin.task.is_some()),
        );
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: selected.request.id,
                expected_revision: selected.request.revision,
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
        if requires_answer_confirmation(&input.answer.payload, confirmed) {
            self.confirmation = Some(input);
            self.confirmation_focus = ConfirmationFocusState::InitialCancelPending;
            cx.on_next_frame(window, |view, window, cx| {
                view.focus_confirmation_if_pending(window, cx);
            });
            cx.notify();
            return;
        }
        self.begin_submission(input, cx);
    }

    pub(super) fn answer_manual_draft(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.draft.trim().is_empty() {
            self.answer_selected_choice(window, cx);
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
        self.choose(option, payload, false, window, cx);
    }

    pub(super) fn answer_footer(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.selected_answer_choice().is_some() {
            self.answer_selected_choice(window, cx);
        } else {
            self.answer_manual_draft(window, cx);
        }
    }

    pub(super) fn answer_selected_choice(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some((option, payload)) = self.selected_answer_choice() else {
            self.state.answer_status = Some(CHOOSE_ANSWER_HINT.into());
            cx.notify();
            return;
        };
        self.choose(option, payload, false, window, cx);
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
            self.confirmation = None;
            self.confirmation_focus = ConfirmationFocusState::Idle;
            self.submit(input, cx);
        } else {
            self.state.error =
                Some("Check the answer against this question's limits. Your draft is kept.".into());
            cx.notify();
        }
    }

    pub(super) fn finish_successful_answer(
        &mut self,
        command: CommandId,
        learning: ManualAnswerLearningStatus,
        cx: &mut Context<Self>,
    ) {
        let finished = self.state.finish_answer(command, Ok(()));
        let scope_changed = self.take_pending_scope_reload();
        if finished && !scope_changed {
            let confirmation = match learning {
                ManualAnswerLearningStatus::Unavailable => {
                    "Answer recorded; learning could not be updated."
                }
                ManualAnswerLearningStatus::NotApplicable
                | ManualAnswerLearningStatus::Disabled
                | ManualAnswerLearningStatus::Drained => "Answer recorded",
            };
            self.notices.confirm_action(confirmation, Instant::now());
        }
        cx.emit(InboxCountInvalidated {
            snoozed_decisions: self.state.snoozed.clone(),
        });
        self.reload_after_answer(cx);
    }

    pub(super) fn submit(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        let command = input.answer.command;
        let data = self.data.clone();
        self.answer_task = Some(cx.spawn(async move |this, cx| {
            let result = data.answer_decision(input).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(learning) => {
                        this.finish_successful_answer(command, learning, cx);
                    }
                    Err(AnswerSubmissionError::Rejected(reason)) => {
                        let finished = this.state.finish_rejected_answer(command, reason);
                        this.take_pending_scope_reload();
                        if finished {
                            this.reload_after_answer(cx);
                        }
                    }
                    Err(AnswerSubmissionError::RetrySameCommand(error)) => {
                        this.state.finish_answer_with_status(
                            command,
                            retry_answer_status(&error).to_owned(),
                        );
                        let scope_reload = this.take_pending_scope_reload();
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        } else if scope_reload {
                            this.reload(false, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.state.retry_answer() {
            self.submit(input, cx);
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
    }

    pub(super) fn reload_after_answer(&mut self, cx: &mut Context<Self>) {
        self.reload(false, cx);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConfirmationKeyAction {
    Cancel,
    Confirm,
    FocusNext,
    FocusPrevious,
    Swallow,
}

pub(super) fn confirmation_key_action(
    key: &str,
    is_held: bool,
    shift: bool,
    focus: ConfirmationButtonFocus,
) -> ConfirmationKeyAction {
    match key {
        "escape" => ConfirmationKeyAction::Cancel,
        "enter" | "space" if !is_held && focus == ConfirmationButtonFocus::Cancel => {
            ConfirmationKeyAction::Cancel
        }
        "enter" | "space" if !is_held && focus == ConfirmationButtonFocus::Approve => {
            ConfirmationKeyAction::Confirm
        }
        "tab" if !is_held && shift => ConfirmationKeyAction::FocusPrevious,
        "tab" if !is_held => ConfirmationKeyAction::FocusNext,
        _ => ConfirmationKeyAction::Swallow,
    }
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
