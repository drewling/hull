use super::*;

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

#[path = "tests/approval.rs"]
mod approval;
#[path = "tests/keys.rs"]
mod keys;
#[path = "tests/refresh.rs"]
mod refresh;
