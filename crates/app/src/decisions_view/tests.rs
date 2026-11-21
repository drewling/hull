use super::*;

pub(crate) fn answer_settled(view: &DecisionsView) -> bool {
    !view.state.answer_in_flight
        && view.state.pending_answer.is_none()
        && view.direct_decision_loading.is_none()
}

pub(crate) fn answer_ready(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state.selected == Some(decision)
        && view.state.can_answer()
        && view.direct_decision_loading.is_none()
}

pub(crate) fn answer_retry_state(view: &DecisionsView) -> Option<(CommandId, FocusHandle)> {
    if !view.state.can_retry_answer() {
        return None;
    }
    let command = view.state.pending_answer.as_ref()?.answer.command;
    Some((command, view.focus_handle.clone()))
}

pub(crate) fn selected_is(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state.selected == Some(decision)
}

pub(crate) fn has_row(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state.rows.iter().any(|row| row.request.id == decision)
}

pub(crate) fn prepare_confirmation(
    view: &mut DecisionsView,
    decision: DecisionId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<DecisionsView>,
) -> bool {
    let Some(request) = view
        .state
        .rows
        .iter()
        .find(|row| row.request.id == decision)
        .map(|row| row.request.clone())
    else {
        return false;
    };
    let Some(option) = request.response_options.first() else {
        return false;
    };
    view.confirmation = Some(AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option.id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text(option.label.clone()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    });
    view.confirmation_focus = ConfirmationFocusState::Active;
    view.confirmation_cancel_focus.focus(window, cx);
    true
}

pub(crate) fn confirmation_decision(view: &DecisionsView) -> Option<DecisionId> {
    view.confirmation
        .as_ref()
        .map(|answer| answer.answer.decision)
}

pub(crate) fn select_row(
    view: &mut DecisionsView,
    decision: DecisionId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<DecisionsView>,
) {
    view.select(decision, true, window, cx);
}

pub(crate) fn choose_first(
    view: &mut DecisionsView,
    decision: DecisionId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<DecisionsView>,
) {
    view.select_answer_choice(decision, 0, window, cx);
    view.answer_selected_choice(window, cx);
}

#[test]
fn scoped_inbox_queries_use_only_the_authorized_project() {
    let first = ProjectId::new();
    let second = ProjectId::new();
    let unauthorized = ProjectId::new();
    let authorized = [first, second];

    assert_eq!(
        inbox_query_project_ids(&authorized, Some(second)),
        vec![second]
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, Some(unauthorized)),
        Vec::<ProjectId>::new()
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, None),
        authorized.to_vec()
    );
}

mod actions;
mod approval;
mod correction;
mod correction_pending;
mod handling;
mod inline;
mod keyboard_overrides;
mod keys;
mod refresh;
mod scroll;
