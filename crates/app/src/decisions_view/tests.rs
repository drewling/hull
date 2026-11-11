use super::*;

pub(crate) fn contains_visible_decision(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state
        .visible_rows()
        .any(|row| row.request.id == decision)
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

mod approval;
mod keys;
mod refresh;
