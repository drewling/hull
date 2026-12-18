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
    view.answer_selected_choice(cx);
}

#[test]
fn scoped_inbox_queries_use_only_the_authorized_project() {
    let first = ProjectId::new();
    let second = ProjectId::new();
    let unauthorized = ProjectId::new();
    let authorized = [first, second];
    let mission = hull_core::MissionId::new();
    let parent = hull_core::Scope::new(first, Some(mission), None).unwrap();
    let slice =
        hull_core::Scope::new(first, Some(mission), Some(hull_core::SliceId::new())).unwrap();
    assert!(parent.contains(slice));
    assert!(!slice.contains(parent));
    assert!(!parent.contains(hull_core::Scope::new(second, Some(mission), None).unwrap()));
    assert!(
        !parent.contains(
            hull_core::Scope::new(first, Some(hull_core::MissionId::new()), None).unwrap()
        )
    );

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

mod approval;
mod inline;
mod keys;
mod refresh;
