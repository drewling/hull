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
fn direct_detail_stays_separate_from_inbox_rows_and_pagination() {
    let (listed, _) = fixture();
    let (direct, _) = fixture();
    let listed_id = listed.request.id;
    let direct_id = direct.request.id;
    let direct_question = direct.request.question.clone();
    let mut state = InboxState::default();
    let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    let mut loaded_page = page(vec![listed]);
    loaded_page.next = Some(DecisionInboxCursor {
        actor: Actor::User,
        authorized_projects: Vec::new(),
        filter: DecisionInboxFilter::WaitingOnYou,
        high_water: EventCursor::new(7),
        after: None,
    });
    state.finish_load(load, Ok(loaded_page), false);
    let cursor = state.next.clone();

    assert!(state.begin_direct_detail(direct_id));
    assert!(state.finish_direct_detail(direct_id, Some(direct)));
    assert_eq!(state.direct_detail_id(), Some(direct_id));
    assert_eq!(state.selected().unwrap().request.question, direct_question);
    assert_eq!(state.rows.len(), 1);
    assert_eq!(state.next, cursor);

    assert!(state.select(Some(listed_id)));
    assert_eq!(state.direct_detail_id(), None);
    assert_eq!(state.rows.len(), 1);
    assert_eq!(state.next, cursor);
}

#[test]
fn changing_inbox_filter_clears_detail_and_keeps_question_state() {
    let (snapshot, _) = fixture();
    let decision = snapshot.request.id;
    let mut state = InboxState::default();
    let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
    assert_eq!(state.selected, Some(decision));

    state.draft = "An unsent answer".into();
    state.answer_status = Some("Review the answer".into());
    state.change_filter(DecisionInboxFilter::WaitingOnYou);
    assert_eq!(
        state.selected,
        Some(decision),
        "the active tab is not a switch"
    );

    state.change_filter(DecisionInboxFilter::Answered);
    assert!(state.selected.is_none());
    assert!(state.selected().is_none());
    assert!(!state.can_answer());
    assert_eq!(state.draft, "");

    state.change_filter(DecisionInboxFilter::WaitingOnYou);
    assert!(state.select(Some(decision)));
    assert_eq!(state.draft, "An unsent answer");
    assert_eq!(state.answer_status.as_deref(), Some("Review the answer"));

    state.change_filter(DecisionInboxFilter::Answered);
    let answered_load = state.begin_load(DecisionInboxFilter::Answered);
    assert!(state.finish_load(answered_load, Ok(page(vec![])), false));
    assert_eq!(state.empty_message(), "No answered decisions yet");
    assert_eq!(state.visible_rows().count(), 0);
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
fn navigation_follows_project_groups_and_snooze_can_be_undone() {
    let (alpha, _) = fixture();
    let (beta, _) = fixture();
    let alpha_project = alpha.request.scope.project();
    let beta_project = beta.request.scope.project();
    let alpha_id = alpha.request.id;
    let beta_id = beta.request.id;
    let mut state = InboxState {
        project_names: HashMap::from([
            (alpha_project, "Alpha".to_owned()),
            (beta_project, "Beta".to_owned()),
        ]),
        ..InboxState::default()
    };
    let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    state.finish_load(load, Ok(page(vec![beta, alpha])), false);

    assert_eq!(state.selected, Some(alpha_id));
    assert_eq!(state.move_selection(1), Some(beta_id));
    assert_eq!(state.snooze_selected(), Some(beta_id));
    assert_eq!(
        state
            .visible_rows()
            .map(|row| row.request.id)
            .collect::<Vec<_>>(),
        vec![alpha_id]
    );
    assert_eq!(state.displayed_waiting_count(2), 1);
    assert!(state.undo_snooze(beta_id));
    assert_eq!(state.displayed_waiting_count(2), 2);
    assert_eq!(state.visible_rows().count(), 2);
    assert_eq!(state.move_selection(-1), Some(alpha_id));
}

#[test]
fn retry_stays_marked_in_flight_and_blocks_new_answers_until_result() {
    let (snapshot, input) = fixture();
    let mut state = InboxState::default();
    let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    state.finish_load(load, Ok(page(vec![snapshot])), false);

    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer(input.answer.command, Err("unknown outcome".into())));
    assert!(state.can_retry_answer());
    assert!(!state.answer_retry_in_flight);

    let retry = state.retry_answer().expect("failed answer can be retried");
    assert_eq!(retry.answer.command, input.answer.command);
    assert!(state.answer_retry_in_flight);
    assert_eq!(
        state.answer_status.as_deref(),
        Some("Retrying your answer…")
    );
    assert!(!state.can_answer());
    assert!(!state.begin_answer(input.clone()));
    assert_eq!(
        state
            .pending_answer
            .as_ref()
            .map(|pending| pending.answer.command),
        Some(input.answer.command),
        "an in-flight retry keeps the original answer command"
    );

    assert!(state.finish_answer(retry.answer.command, Err("still unavailable".into())));
    assert!(!state.answer_retry_in_flight);
    assert!(state.can_retry_answer());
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

#[test]
fn stale_results_and_loading_delay() {
    let mut s = InboxState::default();
    let old = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    let current = s.begin_load(DecisionInboxFilter::Answered);
    assert!(!s.finish_load(old, Ok(page(vec![])), false));
    assert!(!s.finish_load(old, Err("stale".into()), false));
    assert!(!s.skeleton_visible(s.loading_since + Duration::from_millis(149)));
    assert!(s.skeleton_visible(s.loading_since + Duration::from_millis(150)));
    assert!(s.finish_load(current, Ok(page(vec![])), false));
    assert_eq!(s.empty_message(), "No answered decisions yet");
    assert!(!s.can_answer());
}

#[test]
fn external_refresh_keeps_selected_draft_and_blocks_unknown_answer() {
    let (snapshot, _) = fixture();
    let id = snapshot.request.id;
    let mut state = InboxState::default();
    let initial = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(initial, Ok(page(vec![snapshot])), false));
    assert!(state.select(Some(id)));
    state.draft = "Keep the existing choice".into();

    let reconciliation = state.begin_reconciliation(id).unwrap();
    let refresh = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(refresh, Ok(page(vec![])), false));
    assert_eq!(state.selected, Some(id));
    assert_eq!(state.draft, "Keep the existing choice");
    assert!(!state.can_answer());

    assert!(state.finish_reconciliation(id, reconciliation, Err("offline".into())));
    assert!(state.selected().is_some());
    assert_eq!(state.draft, "Keep the existing choice");
    assert!(!state.can_answer());
    assert!(
        state
            .answer_status
            .as_deref()
            .is_some_and(|message| message.contains("Could not confirm"))
    );
}

#[test]
fn failure_keeps_exact_retry_success_waits_for_refresh() {
    let (snapshot, input) = fixture();
    let mut s = InboxState::default();
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Ok(page(vec![snapshot])), false);
    s.draft = "Keep my draft".into();
    s.answer_confirmation = Some("Answered: Previous answer".into());
    assert!(s.begin_answer(input.clone()));
    assert_eq!(s.answer_confirmation, None);
    assert!(s.retry_answer().is_none());
    assert!(!s.finish_answer(CommandId::new(), Ok(())));
    assert!(s.finish_answer(input.answer.command, Err("offline".into())));
    assert_eq!(s.draft, "Keep my draft");
    assert!(s.answer_status.as_ref().unwrap().contains("draft is kept"));
    let retry = s.retry_answer().unwrap();
    assert_eq!(retry.answer.command, input.answer.command);
    assert!(s.finish_answer(retry.answer.command, Ok(())));
    assert!(!s.can_answer());
    assert_eq!(s.draft, "");
    assert_eq!(
        s.answer_status.as_deref(),
        Some("Answer recorded · not delivered yet")
    );
    assert_eq!(s.answer_confirmation.as_deref(), Some("Answered: Keep"));
    let refresh = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert_eq!(s.answer_confirmation.as_deref(), Some("Answered: Keep"));
    assert!(s.finish_load(refresh, Ok(page(vec![])), false));
    assert_eq!(s.answer_confirmation.as_deref(), Some("Answered: Keep"));
    assert!(s.select(None));
    assert_eq!(s.answer_confirmation, None);
    s.answer_confirmation = Some("Answered: Keep".into());
    s.change_filter(DecisionInboxFilter::Answered);
    assert_eq!(s.answer_confirmation, None);
    s.status = InboxStatus::Disconnected;
    assert!(!s.can_answer());
}

#[test]
fn answer_confirmation_names_the_selected_option() {
    let (mut snapshot, mut input) = fixture();
    let selected_option = DecisionOptionId::new();
    snapshot.request.response_options.push(DecisionOption {
        id: selected_option,
        response: DecisionResponseKind::Choose,
        label: "Wait for more evidence".into(),
        constraints: vec![],
        action: None,
    });
    input.answer.payload = DecisionResponsePayload::Choose {
        value: DecisionValue::Text("Wait for more evidence".into()),
    };
    input.answer.selected_option = selected_option;

    let mut state = InboxState::default();
    let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
    assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer(input.answer.command, Ok(())));

    assert_eq!(
        state.answer_confirmation.as_deref(),
        Some("Answered: Wait for more evidence")
    );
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
    input.answer.payload = hull_core::DecisionResponsePayload::Approve;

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
fn definitive_rejection_releases_pending_answer_but_requires_fresh_question() {
    let (snapshot, input) = fixture();
    let mut s = InboxState::default();
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Ok(page(vec![snapshot.clone()])), false);
    s.draft = "Keep this draft".into();
    assert!(s.begin_answer(input.clone()));
    assert!(!s.finish_rejected_answer(CommandId::new(), AnswerRejection::QuestionChanged));
    assert!(s.answer_in_flight);
    assert!(s.finish_rejected_answer(input.answer.command, AnswerRejection::QuestionChanged));
    assert!(s.pending_answer.is_none());
    assert!(!s.answer_in_flight);
    assert!(s.retry_answer().is_none());
    assert!(!s.can_answer());
    assert_eq!(s.draft, "Keep this draft");
    assert!(!s.finish_answer(input.answer.command, Ok(())));
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Ok(page(vec![snapshot])), false);
    let mut corrected = input;
    corrected.answer.command = CommandId::new();
    assert!(s.begin_answer(corrected));
}

#[test]
fn stale_or_wrong_payload_keeps_draft_without_dispatching() {
    let (snapshot, input) = fixture();
    let mut s = InboxState::default();
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Ok(page(vec![snapshot])), false);
    s.draft = "Do not lose this".into();
    let mut stale = input.clone();
    stale.answer.expected_revision = DecisionRevision::new(2).unwrap();
    assert!(!s.begin_answer(stale));
    assert!(s.pending_answer.is_none());
    let mut wrong = input;
    wrong.answer.payload = DecisionResponsePayload::Approve;
    assert!(!s.begin_answer(wrong));
    assert!(s.pending_answer.is_none());
    assert_eq!(s.draft, "Do not lose this");
}

#[test]
fn selection_and_refresh_never_transfer_drafts_between_questions() {
    let (one, _) = fixture();
    let (two, _) = fixture();
    let a = one.request.id;
    let b = two.request.id;
    let mut s = InboxState::default();
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Ok(page(vec![one, two.clone()])), false);
    s.draft = "for a".into();
    assert!(s.select(Some(b)));
    assert_eq!(s.draft, "");
    s.draft = "for b".into();
    assert!(s.select(Some(a)));
    assert_eq!(s.draft, "for a");
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Ok(page(vec![two])), false);
    assert_eq!(s.selected, Some(b));
    assert_eq!(s.draft, "for b");
    let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
    s.finish_load(request, Err("disconnected".into()), false);
    assert_eq!(s.draft, "for b");
    assert!(!s.can_answer());
}
