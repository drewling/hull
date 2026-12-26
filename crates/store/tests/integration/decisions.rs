use super::{create_work, decision_record, decision_request, manual_answer, team};
use hull_core::{
    Actor, ArtifactRef, ContentHash, DecisionId, DecisionRequest, DecisionScope, DecisionState,
    ProjectId, ProjectRelativePath, ReviewLink, Scope, SeatId, TaskId,
};
use hull_store::{CreateDecisionInput, Store, StoreError};
use tempfile::TempDir;

mod away_pages;
mod resolve_block;
mod triage;

/// A seat with work, ready to ask about it.
fn setup() -> (TempDir, Store, ProjectId, SeatId, TaskId) {
    let (directory, store, project, owner) = team();
    let task = create_work(&store, project, owner);
    (directory, store, project, owner, task)
}

fn request(project: ProjectId, requester: SeatId, task: TaskId) -> DecisionRequest {
    let scope = DecisionScope::Project(Scope::of_project(project));
    decision_request(scope, requester, Some(task))
}

fn create(store: &Store, owner: SeatId, request: DecisionRequest) -> Result<(), StoreError> {
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .map(drop)
}

#[test]
fn decision_history_paginates_without_accepting_another_decisions_cursor() {
    let (_directory, store, project, owner, task) = setup();
    let (first, second) = (request(project, owner, task), request(project, owner, task));
    let (first_id, second_id) = (first.id, second.id);
    let option = first.response_options[0].id;
    create(&store, owner, first).unwrap();
    create(&store, owner, second).unwrap();
    store
        .answer_decision(manual_answer(first_id, option, None))
        .unwrap();
    let history = |decision: DecisionId, before, limit| {
        store.decision_history_page(&[project], false, Some(project), decision, before, limit)
    };
    let newest = history(first_id, None, 1).unwrap();
    assert_eq!(
        newest.items[0].kind,
        hull_core::DecisionActivityKind::Answered
    );
    let older = history(first_id, newest.next_before_id, 1).unwrap();
    assert_eq!(older.items[0].kind, hull_core::DecisionActivityKind::Opened);
    let other = history(second_id, None, 10).unwrap();
    assert_eq!(other.items.len(), 1);
    assert!(matches!(
        history(first_id, Some(other.items[0].id), 1),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

#[test]
fn decision_creation_rejects_injected_state_or_unmatched_review_link_without_writing() {
    let (_directory, store, project, owner, task) = setup();
    let mut answered = request(project, owner, task);
    answered.state = DecisionState::Answered;
    let mut unmatched = request(project, owner, task);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("build/report.txt").unwrap(),
        content_hash: ContentHash::sha256(b"verified report"),
        media_type: Some("text/plain".to_owned()),
    };
    let mut mismatched_target = evidence.clone();
    mismatched_target.content_hash = ContentHash::sha256(b"different report");
    unmatched.evidence.push(evidence);
    unmatched.review_links.push(ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: mismatched_target,
    });

    let before = store.work_snapshot(project, task, 10).unwrap();
    for request in [answered, unmatched] {
        let id = request.id;
        assert!(matches!(
            create(&store, owner, request),
            Err(StoreError::Decision(
                hull_store::DecisionErrorKind::InvalidState
            ))
        ));
        let scope = hull_store::DecisionReadScope::new(
            std::slice::from_ref(&project),
            false,
            Some(project),
        );
        assert!(matches!(
            store.get_decision(scope, id),
            Err(StoreError::Decision(
                hull_store::DecisionErrorKind::NotFound
            ))
        ));
        assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    }
}

#[test]
fn duplicate_decision_id_cannot_reset_an_answered_decision() {
    let (_directory, store, project, owner, task) = setup();
    let request = request(project, owner, task);
    let decision = request.id;
    let option = request.response_options[0].id;
    create(&store, owner, request.clone()).unwrap();
    store
        .answer_decision(manual_answer(decision, option, None))
        .unwrap();

    let history = || {
        store
            .decision_history_page(&[project], false, Some(project), decision, None, 20)
            .unwrap()
            .items
    };
    let before = decision_record(&store, project, decision);
    let history_before = history();
    assert!(matches!(
        create(&store, owner, request),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::AlreadyExists
        ))
    ));
    assert_eq!(decision_record(&store, project, decision), before);
    assert_eq!(history(), history_before);
}
