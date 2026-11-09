use super::*;
use hull_core::*;

#[test]
fn failed_scope_refresh_hides_old_decision_and_preserves_its_answer_retry() {
    let (snapshot, input) = fixture();
    let decision = snapshot.request.id;
    let mut state = InboxState {
        status: InboxStatus::Ready,
        ..InboxState::default()
    };
    assert!(state.begin_direct_detail(decision));
    assert!(state.finish_direct_detail(decision, Some(snapshot.clone())));
    state.draft = "A's draft".into();
    assert!(state.begin_answer(input.clone()));

    state.clear_for_project_scope_change();
    assert_eq!(state.rows.as_slice(), &[]);
    assert_eq!(state.direct_detail_id(), None);
    assert!(state.selected().is_none());
    assert!(!state.can_answer());
    assert!(!state.can_retry_answer());
    assert_eq!(
        state
            .pending_answer
            .as_ref()
            .map(|pending| pending.answer.command),
        Some(input.answer.command),
        "switching scope must not cancel the submitted answer"
    );

    let project_b_load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(project_b_load, Err("Project B unavailable".into()), false));
    assert_eq!(state.status, InboxStatus::Failed);
    assert_eq!(state.rows.as_slice(), &[]);
    assert!(state.selected().is_none());
    assert!(!state.can_answer());
    assert!(!state.can_retry_answer());

    assert!(state.finish_answer(input.answer.command, Err("unknown outcome".into())));
    assert!(state.answer_status.is_none());
    assert_eq!(
        state
            .pending_answer
            .as_ref()
            .map(|pending| pending.answer.command),
        Some(input.answer.command)
    );

    let project_a_reload = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(project_a_reload, Ok(page(vec![snapshot])), false));
    assert_eq!(state.selected, Some(decision));
    assert!(state.can_retry_answer());
    assert_eq!(state.draft, "A's draft");
    assert!(
        state
            .answer_status
            .as_deref()
            .is_some_and(|status| status.contains("unknown outcome"))
    );
    assert_eq!(
        state
            .pending_answer
            .as_ref()
            .map(|pending| pending.answer.command),
        Some(input.answer.command)
    );
}

#[test]
fn direct_waiting_decision_stays_read_only_while_reconciliation_is_unknown() {
    let (snapshot, _) = fixture();
    let decision = snapshot.request.id;
    let mut state = InboxState {
        status: InboxStatus::Ready,
        filter: DecisionInboxFilter::Answered,
        ..InboxState::default()
    };

    assert!(state.begin_direct_detail(decision));
    assert!(state.finish_direct_detail(decision, Some(snapshot)));
    assert!(state.can_answer());

    let reconciliation = state
        .begin_reconciliation(decision)
        .expect("selected direct decision can reconcile");
    assert!(!state.can_answer());
    assert!(state.finish_reconciliation(
        decision,
        reconciliation,
        Err("runtime unavailable".into())
    ));
    assert!(!state.can_answer());
}

#[test]
fn failure_keeps_exact_retry_success_waits_for_refresh() {
    let (snapshot, input) = fixture();
    let mut state = InboxState::default();
    let request = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    state.finish_load(request, Ok(page(vec![snapshot])), false);
    state.draft = "Keep my draft".into();
    state.answer_confirmation = Some("Answered: Previous answer".into());
    assert!(state.begin_answer(input.clone()));
    assert_eq!(state.answer_confirmation, None);
    assert!(state.retry_answer().is_none());
    assert!(!state.finish_answer(CommandId::new(), Ok(())));
    assert!(state.finish_answer(input.answer.command, Err("offline".into())));
    assert_eq!(state.draft, "Keep my draft");
    assert!(
        state
            .answer_status
            .as_ref()
            .unwrap()
            .contains("draft is kept")
    );

    let retry = state.retry_answer().unwrap();
    assert_eq!(retry.answer.command, input.answer.command);
    assert!(state.finish_answer(retry.answer.command, Ok(())));
    assert!(!state.can_answer());
    assert_eq!(state.draft, "");
    assert_eq!(
        state.answer_status.as_deref(),
        Some("Answer recorded · not delivered yet")
    );
    assert_eq!(state.answer_confirmation.as_deref(), Some("Answered: Keep"));

    let refresh = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert_eq!(state.answer_confirmation.as_deref(), Some("Answered: Keep"));
    assert!(state.finish_load(refresh, Ok(page(vec![])), false));
    assert_eq!(state.answer_confirmation.as_deref(), Some("Answered: Keep"));
    assert!(state.select(None));
    assert_eq!(state.answer_confirmation, None);
}

#[test]
fn approval_receipt_survives_row_removal_during_completion() {
    let (mut snapshot, mut input) = fixture();
    snapshot.request.question_kind = DecisionQuestionKind::ApproveAction;
    snapshot.request.response_options[0].response = DecisionResponseKind::Approve;
    snapshot.request.response_options[0].label = "Apply this edit".into();
    let path = ProjectRelativePath::new("src/worker.rs").expect("project-relative action path");
    let hash = ContentHash::sha256(b"approval receipt fixture");
    snapshot.request.response_options[0].action = Some(PinnedAction {
        artifact: ArtifactRef {
            path: path.clone(),
            content_hash: hash.clone(),
            media_type: Some("text/plain".into()),
        },
        source_revision: SourceRevision::new(path, hash),
    });
    input.answer.payload = DecisionResponsePayload::Approve;

    let mut state = InboxState::default();
    let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
    assert!(state.begin_answer(input.clone()));
    state.rows.clear();
    assert!(state.finish_answer(input.answer.command, Ok(())));

    assert_eq!(
        state.answer_confirmation.as_deref(),
        Some("Approved: Apply this edit")
    );
    assert_eq!(
        state.answer_status.as_deref(),
        Some("Answer recorded · not delivered yet")
    );
}

#[test]
fn selection_and_refresh_never_transfer_drafts_between_questions() {
    let (one, _) = fixture();
    let (two, _) = fixture();
    let first = one.request.id;
    let second = two.request.id;
    let mut state = InboxState::default();
    let request = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(request, Ok(page(vec![one, two.clone()])), false));

    state.draft = "for first".into();
    assert!(state.select(Some(second)));
    assert_eq!(state.draft, "");
    state.draft = "for second".into();
    assert!(state.select(Some(first)));
    assert_eq!(state.draft, "for first");

    let request = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(request, Ok(page(vec![two])), false));
    assert_eq!(state.selected, Some(second));
    assert_eq!(state.draft, "for second");
    let request = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(request, Err("disconnected".into()), false));
    assert_eq!(state.draft, "for second");
    assert!(!state.can_answer());
}

pub(crate) fn fixture() -> (DecisionSnapshot, AnswerDecisionInput) {
    let now = Timestamp::now();
    let id = DecisionId::new();
    let option = DecisionOptionId::new();
    let snapshot = DecisionSnapshot {
        request: DecisionRequest {
            id,
            revision: DecisionRevision::FIRST,
            scope: Scope::new(ProjectId::new(), None, None).unwrap(),
            created_at: now,
            origin: DecisionOrigin {
                task: None,
                obligation: None,
                requester: SeatId::new(),
            },
            route: vec![DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Current,
            }],
            current_hop: Some(0),
            state: DecisionState::Open,
            urgency: DecisionUrgency::Normal,
            blocked: BlockedWorkContext {
                count: 0,
                items: vec![],
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: "Choose a route".into(),
            response_options: vec![DecisionOption {
                id: option,
                response: DecisionResponseKind::Choose,
                label: "Keep".into(),
                constraints: vec![],
                action: None,
            }],
            evidence: vec![],
            proposal: None,
            review_links: Vec::new(),
        },
        blocker_pin: None,
        source_run: None,
    };
    let input = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: id,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    };
    (snapshot, input)
}

fn page(decisions: Vec<DecisionSnapshot>) -> DecisionInboxPage {
    DecisionInboxPage {
        decisions,
        high_water: EventCursor::ZERO,
        next: None,
    }
}
