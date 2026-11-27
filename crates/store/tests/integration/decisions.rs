use hull_core::CreateWorkInput;
use hull_core::{
    Actor, ArtifactRef, CommandId, ContentHash, DecisionAnswer, DecisionHopState, DecisionId,
    DecisionInboxFilter, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, ProjectId,
    ProjectRelativePath, ReviewLink, Scope, SeatId, TaskId, Timestamp,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, Store, StoreError,
};
use tempfile::TempDir;

mod away_pages;
mod inbox_performance;
mod resolve_block;
mod triage;

#[test]
fn manual_answer_evidence_commits_once_with_the_validated_decision() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let question = request(project, requester, task, item);
    let decision = question.id;
    let option = question.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    let input = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep it reversible".into()),
            },
            proposal: None,
            note: Some("Rollback matters".into()),
        },
        owner: None,
        continuation_wake: None,
    };
    let mut invalid = input.clone();
    invalid.continuation_wake = Some(hull_core::WakeId::new());
    assert!(store.answer_decision(invalid).is_err());
    assert!(store.user_profile().unwrap().evidence.is_empty());
    store.answer_decision(input.clone()).unwrap();
    let profile = store.user_profile().unwrap();
    assert_eq!(profile.evidence.len(), 1);
    assert_eq!(profile.new_evidence_count, 1);
    assert_eq!(
        profile.evidence[0].source,
        hull_core::ProfileEvidenceSource::Answer(decision)
    );
    assert!(
        profile.evidence[0]
            .text
            .contains("Which option should we use?")
    );
    assert!(profile.evidence[0].text.contains("Keep it reversible"));
    assert!(profile.evidence[0].text.contains("Rollback matters"));
    store.answer_decision(input).unwrap();
    assert_eq!(store.user_profile().unwrap(), profile);
    store
        .commit_profile_rewrite(profile.revision, "Reversible choices matter")
        .unwrap();
    assert_eq!(store.user_profile().unwrap().new_evidence_count, 0);
}

#[test]
fn user_override_records_reason_only_when_learning_is_enabled() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let question = request(project, requester, task, item);
    let decision = question.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    let route = AdvanceDecisionRouteInput {
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::User,
        owner: None,
        user_override_reason: Some("Avoid an irreversible change".into()),
    };
    store.advance_decision_route(route.clone()).unwrap();
    let profile = store.user_profile().unwrap();
    assert_eq!(profile.evidence.len(), 1);
    assert_eq!(
        profile.evidence[0].source,
        hull_core::ProfileEvidenceSource::Override(decision)
    );
    assert!(
        profile.evidence[0]
            .text
            .contains("Avoid an irreversible change")
    );
    assert!(matches!(
        store.advance_decision_route(route),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert_eq!(store.user_profile().unwrap(), profile);

    let forgotten_id = profile.evidence[0].id;
    let second = request(project, requester, task, item);
    let second_id = second.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: second,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: second_id,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            owner: None,
            user_override_reason: Some("Keep it concise".into()),
        })
        .unwrap();
    let profile = store.user_profile().unwrap();
    store.set_profile_learning(profile.revision, false).unwrap();
    let another = request(project, requester, task, item);
    let another_id = another.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: another,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: another_id,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            owner: None,
            user_override_reason: Some("No learning while paused".into()),
        })
        .unwrap();
    let paused = store.user_profile().unwrap();
    assert!(!paused.learning_enabled);
    assert_eq!(paused.evidence, profile.evidence);
    assert_eq!(paused.new_evidence_count, 2);
    store
        .forget_profile_evidence(paused.revision, forgotten_id)
        .unwrap();
    let forgotten = store.user_profile().unwrap();
    assert!(forgotten.text.is_empty());
    assert!(forgotten.previous_text.is_none());
    assert!(forgotten.rewrite_required);
    assert!(forgotten.forget_rebuild_required);
    assert_eq!(forgotten.new_evidence_count, 0);
    assert_eq!(forgotten.evidence.len(), 1);
    store
        .set_profile_learning(forgotten.revision, true)
        .unwrap();
    let question = request(project, requester, task, item);
    let next = question.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: next,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            owner: None,
            user_override_reason: Some("Another choice".into()),
        })
        .unwrap();
    let pending = store.user_profile().unwrap();
    assert!(pending.forget_rebuild_required);
    assert_eq!(pending.new_evidence_count, 1);
    store
        .commit_profile_rewrite(pending.revision, "Rebuilt")
        .unwrap();
    assert!(!store.user_profile().unwrap().forget_rebuild_required);
}

#[test]
fn evidence_capacity_retains_recent_user_overrides() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut last = None;
    for index in 0..65 {
        let question = request(project, requester, task, item);
        let decision = question.id;
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request: question,
            })
            .unwrap();
        store
            .advance_decision_route(AdvanceDecisionRouteInput {
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::User,
                owner: None,
                user_override_reason: Some(format!("Reason {index}")),
            })
            .unwrap();
        last = Some(decision);
    }
    let profile = store.user_profile().unwrap();
    assert_eq!(profile.evidence.len(), hull_core::USER_PROFILE_MAX_EVIDENCE);
    assert_eq!(profile.new_evidence_count, 65);
    assert!(serde_json::to_vec(&profile).unwrap().len() <= hull_core::USER_PROFILE_MAX_BYTES);
    assert!(profile.evidence.iter().any(
        |row| Some(row.source.clone()) == last.map(hull_core::ProfileEvidenceSource::Override)
    ));
}

#[test]
fn large_overrides_stay_bounded_without_blocking_decision_routes() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut last = None;
    for _ in 0..24 {
        let question = request(project, requester, task, item);
        let decision = question.id;
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request: question,
            })
            .unwrap();
        store
            .advance_decision_route(AdvanceDecisionRouteInput {
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::User,
                owner: None,
                user_override_reason: Some("é".repeat(4000)),
            })
            .unwrap();
        last = Some(decision);
    }
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            last.unwrap(),
        )
        .unwrap();
    assert_eq!(record.overrides[0].reason, "é".repeat(4000));
    let profile = store.user_profile().unwrap();
    assert!(!profile.evidence.is_empty());
    assert!(profile.evidence.len() < 24);
    assert!(serde_json::to_vec(&profile).unwrap().len() <= hull_core::USER_PROFILE_MAX_BYTES);
}

#[test]
fn historical_briefing_keeps_question_open_after_later_answer() {
    use hull_core::{
        AwayBriefingInput, AwayIntervalId, AwayPolicyRevision, BriefingKind, PresenceMode,
        SetPresenceInput,
    };
    let (_directory, store, project, requester, task, item, owner) = setup();
    let question = request(project, requester, task, item);
    let decision = question.id;
    let option = question.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    let interval = AwayIntervalId::new();
    for (revision, mode) in [(1, PresenceMode::Away), (2, PresenceMode::Present)] {
        store
            .set_presence(SetPresenceInput {
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(revision).unwrap(),
                mode,
                interval: Some(interval),
            })
            .unwrap();
    }
    let input = AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let before = store.away_briefing(input.clone()).unwrap();
    assert!(
        before
            .items
            .iter()
            .any(|item| item.decision == Some(decision) && item.kind == BriefingKind::Waiting)
    );
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("keep".to_owned()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .unwrap();
    assert_eq!(store.away_briefing(input).unwrap().items, before.items);
}

#[test]
fn briefing_shows_answer_not_waiting_when_question_is_answered_while_away() {
    use hull_core::{
        AwayBriefingInput, AwayIntervalId, AwayPolicyRevision, BriefingKind, PresenceMode,
        SetPresenceInput,
    };
    let (_directory, store, project, requester, task, item, owner) = setup();
    let question = request(project, requester, task, item);
    let decision = question.id;
    let option = question.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    let interval = AwayIntervalId::new();
    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("keep".to_owned()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .unwrap();
    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .unwrap();
    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();
    let answered: Vec<_> = briefing
        .items
        .iter()
        .filter(|item| {
            item.decision == Some(decision) && item.kind == BriefingKind::DecisionAnswered
        })
        .collect();
    assert_eq!(answered.len(), 1);
    assert_eq!(
        answered[0].summary.as_deref(),
        Some("Which option should we use?")
    );
    assert_eq!(
        answered[0].detail.as_deref(),
        Some("Keep the current route · keep")
    );
    let returned = store.latest_returned_away_interval().unwrap().unwrap();
    assert!(answered[0].occurred_at >= returned.started_at);
    assert!(answered[0].occurred_at <= returned.ended.unwrap().returned_at);
    assert!(
        !briefing
            .items
            .iter()
            .any(|item| item.decision == Some(decision) && item.kind == BriefingKind::Waiting)
    );
}

fn assert_answered_history(store: &Store, project: ProjectId, decision: DecisionId) {
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(record.snapshot.request.state, DecisionState::Answered);
    let history = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    assert_eq!(
        history
            .items
            .iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>(),
        vec![
            hull_core::DecisionActivityKind::Opened,
            hull_core::DecisionActivityKind::Routed,
            hull_core::DecisionActivityKind::Answered
        ]
    );
}

fn setup() -> (TempDir, Store, ProjectId, SeatId, TaskId, TaskId, SeatId) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    let task = TaskId::new();
    let item = TaskId::new();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(project, "Decision project", &root)
        .unwrap();
    store
        .create_seat(project, requester, "Requester", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Work".to_owned(),
            outcome: "Outcome".to_owned(),
            done_condition: "Done".to_owned(),
            owner: requester,
        })
        .unwrap();
    super::ensure_test_seat(&store, project, requester).unwrap();
    (directory, store, project, requester, task, item, requester)
}

fn request(project: ProjectId, requester: SeatId, task: TaskId, _item: TaskId) -> DecisionRequest {
    let now = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(Scope::new(project, None, None).unwrap()),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            requester,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: hull_core::BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option should we use?".to_owned(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Keep the current route".to_owned(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn two_decisions_with_first_routed() -> (TempDir, Store, ProjectId, DecisionId, DecisionId) {
    let (directory, store, project, requester, task, item, owner) = setup();
    let first = request(project, requester, task, item);
    let second = request(project, requester, task, item);
    let first_id = first.id;
    let second_id = second.id;
    for request in [first, second] {
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request,
            })
            .unwrap();
    }
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: first_id,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            owner: None,
            user_override_reason: Some("Owner unavailable".to_owned()),
        })
        .unwrap();
    (directory, store, project, first_id, second_id)
}

#[test]
fn decision_history_paginates_without_accepting_another_decisions_cursor() {
    let (_directory, store, project, first_id, second_id) = two_decisions_with_first_routed();
    let first_page = store
        .decision_history_page(&[project], false, Some(project), first_id, None, 1)
        .unwrap();
    let second_history = store
        .decision_history_page(&[project], false, Some(project), second_id, None, 10)
        .unwrap();
    assert_eq!(second_history.items.len(), 1);
    assert_eq!(
        first_page.items[0].kind,
        hull_core::DecisionActivityKind::Routed
    );
    assert!(matches!(
        store.decision_history_page(
            &[project],
            false,
            Some(project),
            first_id,
            Some(second_history.items[0].id),
            1
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

#[test]
fn decision_history_paginates_to_the_opened_event() {
    let (_directory, store, project, first_id, _) = two_decisions_with_first_routed();
    let first_page = store
        .decision_history_page(&[project], false, Some(project), first_id, None, 1)
        .unwrap();
    assert_eq!(
        first_page.items[0].kind,
        hull_core::DecisionActivityKind::Routed
    );
    let next = store
        .decision_history_page(
            &[project],
            false,
            Some(project),
            first_id,
            first_page.next_before_id,
            1,
        )
        .unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].kind, hull_core::DecisionActivityKind::Opened);
    assert!(next.next_before_id.is_none());
}

fn review_link_fixture() -> (ArtifactRef, Vec<ReviewLink>) {
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("build/report.txt").unwrap(),
        content_hash: ContentHash::sha256(b"verified report"),
        media_type: Some("text/plain".to_owned()),
        integrity_commitment: None,
    };
    let review_links = vec![
        ReviewLink::Url {
            label: "Issue".to_owned(),
            target: "https://example.com/issues/42".to_owned(),
        },
        ReviewLink::ProjectFile {
            label: "Plan".to_owned(),
            target: ProjectRelativePath::new("docs/plan.md").unwrap(),
        },
        ReviewLink::Artifact {
            label: "Build report".to_owned(),
            target: artifact.clone(),
        },
    ];
    (artifact, review_links)
}

#[test]
fn decision_create_route_answer_and_history_survive_reopen() {
    let (directory, store, project, requester, task, item, owner) = setup();
    let path = directory.path().join("decision.sqlite3");
    let mut request = request(project, requester, task, item);
    let (artifact, review_links) = review_link_fixture();
    request.evidence.push(artifact);
    request.review_links.clone_from(&review_links);
    let decision = request.id;
    let option = request.response_options[0].id;
    let create = CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    };
    store.create_decision(create).unwrap();
    let created_record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();

    let route = AdvanceDecisionRouteInput {
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(requester),
        owner: Some(owner),
        user_override_reason: None,
    };
    store.advance_decision_route(route).unwrap();
    let waiting = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(waiting.decisions.len(), 1);
    assert_eq!(waiting.decisions[0].request.id, decision);
    let mut routed = waiting.decisions[0].clone();
    assert_eq!(routed.request.current_holder(), Some(Actor::User));
    assert_eq!(routed.request.current_hop, Some(1));
    assert_eq!(
        routed.request.revision,
        DecisionRevision::FIRST.next().unwrap()
    );
    let before = &created_record.snapshot;
    routed.request.current_hop = before.request.current_hop;
    routed.request.revision = before.request.revision;
    routed.request.route.clone_from(&before.request.route);
    assert_eq!(&routed, before);

    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("keep".to_owned()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    };
    assert!(created_record.answer.is_none());
    store.answer_decision(answer.clone()).unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let answered_record = reopened
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(answered_record.snapshot.request.review_links, review_links);
    assert_eq!(answered_record.answer, Some(answer.answer));
    assert!(answered_record.snapshot.request.revision > created_record.snapshot.request.revision);
    let connection = rusqlite::Connection::open(&path).unwrap();
    let decision_rows: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM decisions WHERE decision_id=?1",
            [decision.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(decision_rows, 1);
    assert_answered_history(&reopened, project, decision);
}

#[test]
fn decision_creation_rejects_injected_terminal_state_without_writing() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut request = request(project, requester, task, item);
    request.state = DecisionState::Answered;
    request.current_hop = None;
    request.route[0].state = DecisionHopState::Answered;
    request.route[1].state = DecisionHopState::Answered;
    let id = request.id;
    let before = store.work_snapshot(project, task, 10).unwrap();
    let result = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    });
    assert!(matches!(
        result,
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
}

#[test]
fn decision_creation_rejects_unmatched_artifact_review_link_without_writing() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut request = request(project, requester, task, item);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("build/report.txt").unwrap(),
        content_hash: ContentHash::sha256(b"verified report"),
        media_type: Some("text/plain".to_owned()),
        integrity_commitment: None,
    };
    let mut mismatched_target = evidence.clone();
    mismatched_target.content_hash = ContentHash::sha256(b"different report");
    request.evidence.push(evidence);
    request.review_links.push(ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: mismatched_target,
    });

    let id = request.id;
    let before = store.work_snapshot(project, task, 10).unwrap();
    let result = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    });
    assert!(matches!(
        result,
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
}

#[test]
fn decision_creation_can_start_with_a_lead_as_current_holder() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut request = request(project, requester, task, item);
    request.route[0].holder = Actor::User;
    request.route[1].holder = Actor::Seat(requester);

    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: request.clone(),
        })
        .unwrap();
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[], true, Some(project)),
            request.id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));

    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            request.id,
        )
        .unwrap();
    assert_eq!(record.snapshot.request.current_holder(), Some(Actor::User));
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, request.id);
}

#[test]
fn duplicate_decision_id_cannot_reset_an_answered_decision() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let request = request(project, requester, task, item);
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: request.clone(),
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("keep".to_owned()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .unwrap();

    let before = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    let history_before = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    let duplicate = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    });

    assert!(matches!(
        duplicate,
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::AlreadyExists
        ))
    ));
    assert_eq!(
        store
            .get_decision(
                hull_store::DecisionReadScope::new(&[project], false, Some(project),),
                decision,
            )
            .unwrap(),
        before
    );
    let history_after = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    assert_eq!(history_after.items, history_before.items);
}

#[test]
fn decision_creation_rejects_foreign_project_route_holder_without_writing() {
    let (directory, store, project, requester, task, item, owner) = setup();
    let foreign_project = ProjectId::new();
    let foreign_seat = SeatId::new();
    let foreign_root = directory.path().join(format!("project-{foreign_project}"));
    std::fs::create_dir_all(&foreign_root).unwrap();
    store
        .create_project(foreign_project, "Foreign project", &foreign_root)
        .unwrap();
    store
        .create_seat(foreign_project, foreign_seat, "Foreign holder", "worker")
        .unwrap();
    let mut request = request(project, requester, task, item);
    request.route[1].holder = Actor::Seat(foreign_seat);
    let before = store.work_snapshot(project, task, 10).unwrap();
    let result = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request: request.clone(),
    });
    assert!(matches!(
        result,
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            request.id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
}

#[test]
fn route_override_reason_is_preserved_in_event_history() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let request = request(project, requester, task, item);
    let decision = request.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            owner: None,
            user_override_reason: Some("Urgent owner unavailable".to_owned()),
        })
        .unwrap();
    let latest = store
        .decision_history_page(&[project], false, Some(project), decision, None, 1)
        .unwrap();
    assert_eq!(latest.items.len(), 1);
    let older = store
        .decision_history_page(
            &[project],
            false,
            Some(project),
            decision,
            latest.next_before_id,
            1,
        )
        .unwrap();
    assert!(latest.next_before_id.is_some());
    assert_eq!(older.items.len(), 1);
    assert!(older.next_before_id.is_none());
    let history_items: Vec<_> = latest.items.into_iter().chain(older.items).collect();
    assert!(
        history_items
            .iter()
            .any(|item| item.kind == hull_core::DecisionActivityKind::Routed
                && item.reason.as_deref() == Some("Urgent owner unavailable"))
    );
}

#[test]
fn answered_decision_retains_full_override_reason_after_reopen() {
    let (directory, store, project, requester, task, item, owner) = setup();
    let request = request(project, requester, task, item);
    let decision = request.id;
    let option = request.response_options[0].id;
    let reason = format!("Before: {} end", "é".repeat(4_000));
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            owner: None,
            user_override_reason: Some(reason.clone()),
        })
        .unwrap();
    let answer = DecisionAnswer {
        decision,
        command: CommandId::new(),
        actor: Actor::User,
        origin: hull_core::AnswerOrigin::Manual,
        selected_option: option,
        payload: DecisionResponsePayload::Choose {
            value: DecisionValue::Text("keep".into()),
        },
        proposal: None,
        note: Some("Keep this answer".into()),
    };
    store
        .answer_decision(AnswerDecisionInput {
            answer: answer.clone(),
            owner: None,
            continuation_wake: None,
        })
        .unwrap();
    drop(store);
    let reopened = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    let record = reopened
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(record.answer, Some(answer));
    assert!(record.overrides.iter().any(|entry| entry.reason == reason));
    let first = reopened
        .decision_history_page(&[project], false, Some(project), decision, None, 1)
        .unwrap();
    let second = reopened
        .decision_history_page(
            &[project],
            false,
            Some(project),
            decision,
            first.next_before_id,
            1,
        )
        .unwrap();
    let preview: String = reason.chars().take(512).collect();
    assert!(
        first
            .items
            .iter()
            .chain(second.items.iter())
            .any(|entry| entry.reason.as_deref() == Some(preview.as_str()))
    );
}

#[test]
fn inbox_pages_continue_after_the_last_decision_id() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    for _ in 0..2 {
        let request = request(project, requester, task, item);
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request,
            })
            .unwrap();
    }
    let first = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::InProgressElsewhere,
            None,
            1,
        )
        .unwrap();
    assert_eq!(first.decisions.len(), 1);
    let after_id = first.next_after_id.unwrap();
    let after_page = request(project, requester, task, item);
    let after_page_id = after_page.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: after_page,
        })
        .unwrap();
    let second = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::InProgressElsewhere,
            Some(after_id),
            10,
        )
        .unwrap();
    assert_eq!(second.decisions.len(), 2);
    let repeated = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::InProgressElsewhere,
            Some(after_id),
            10,
        )
        .unwrap();
    assert_eq!(repeated.decisions, second.decisions);
    assert_eq!(second.next_after_id, repeated.next_after_id);
    assert!(second.next_after_id.is_none());
    assert!(
        second
            .decisions
            .iter()
            .any(|decision| decision.request.id == after_page_id)
    );
    assert!(matches!(
        store.decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::InProgressElsewhere,
            Some(DecisionId::new()),
            1,
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    assert!(
        store
            .decision_inbox_page(
                Actor::User,
                &[project],
                false,
                DecisionInboxFilter::Answered,
                Some(after_id),
                1,
            )
            .unwrap()
            .decisions
            .is_empty()
    );
}

#[test]
fn inbox_cursor_keeps_urgency_order_after_its_holder_changes() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let timestamp = Timestamp::now();
    let (mut urgent, mut normal) = (Vec::new(), None);
    for urgency in [
        DecisionUrgency::Urgent,
        DecisionUrgency::Urgent,
        DecisionUrgency::Normal,
    ] {
        let mut question = request(project, requester, task, item);
        question.created_at = timestamp;
        question.urgency = urgency;
        if urgency == DecisionUrgency::Urgent {
            urgent.push(question.id);
        } else {
            normal = Some(question.id);
        }
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request: question,
            })
            .unwrap();
    }
    urgent.sort_unstable();
    let page = |after, limit| {
        store
            .decision_inbox_page(
                Actor::User,
                &[project],
                false,
                DecisionInboxFilter::InProgressElsewhere,
                after,
                limit,
            )
            .unwrap()
    };
    let first = page(None, 1);
    assert_eq!(first.decisions[0].request.id, urgent[0]);
    let cursor = first.next_after_id.unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: cursor,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    let remaining = page(Some(cursor), 10);
    assert_eq!(
        remaining
            .decisions
            .iter()
            .map(|item| item.request.id)
            .collect::<Vec<_>>(),
        vec![urgent[1], normal.unwrap()]
    );
    assert!(remaining.next_after_id.is_none());
}

#[test]
fn inbox_pages_globally_order_more_than_five_hundred_authorized_projects() {
    let (directory, store, project, requester, task, item, owner) = setup();
    let mut projects = vec![project];
    let mut decision_scopes = vec![(project, requester, task, item, owner)];
    for index in 0..2 {
        let scope = create_inbox_project_scope(&store, directory.path(), index);
        projects.push(scope.0);
        decision_scopes.push(scope);
    }
    for index in 0..498 {
        let other = ProjectId::new();
        let root = directory.path().join(format!("project-{other}"));
        std::fs::create_dir_all(&root).unwrap();
        store
            .create_project(other, &format!("Inbox scope {index}"), &root)
            .unwrap();
        projects.push(other);
    }

    for index in 0..105 {
        let (project, requester, task, item, owner) =
            decision_scopes[index % decision_scopes.len()];
        let mut decision = request(project, requester, task, item);
        decision.urgency = if index % 2 == 0 {
            DecisionUrgency::Urgent
        } else {
            DecisionUrgency::Normal
        };
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request: decision,
            })
            .unwrap();
    }

    let first = store
        .decision_inbox_page(
            Actor::User,
            &projects,
            false,
            DecisionInboxFilter::InProgressElsewhere,
            None,
            100,
        )
        .unwrap();
    assert_eq!(first.decisions.len(), 100);
    assert!(
        first.decisions[..53]
            .iter()
            .all(|row| row.request.urgency == DecisionUrgency::Urgent)
    );
    assert!(
        first.decisions[53..]
            .iter()
            .all(|row| row.request.urgency == DecisionUrgency::Normal)
    );

    let after_id = first.next_after_id;
    let second = store
        .decision_inbox_page(
            Actor::User,
            &projects,
            false,
            DecisionInboxFilter::InProgressElsewhere,
            after_id,
            100,
        )
        .unwrap();
    assert_eq!(second.decisions.len(), 5);
    assert!(second.next_after_id.is_none());
    assert!(
        second
            .decisions
            .iter()
            .all(|row| row.request.urgency == DecisionUrgency::Normal)
    );

    inbox_page_respects_changed_authorized_membership(&store, &projects, after_id);

    let mut unauthorized = projects;
    unauthorized.push(ProjectId::new());
    assert!(matches!(
        store.decision_inbox_page(
            Actor::User,
            &unauthorized,
            false,
            DecisionInboxFilter::InProgressElsewhere,
            None,
            100,
        ),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
}

fn inbox_page_respects_changed_authorized_membership(
    store: &Store,
    projects: &[ProjectId],
    after_id: Option<DecisionId>,
) {
    let mut changed_membership = projects.to_vec();
    changed_membership.pop();
    let page = store
        .decision_inbox_page(
            Actor::User,
            &changed_membership,
            false,
            DecisionInboxFilter::InProgressElsewhere,
            after_id,
            100,
        )
        .unwrap();
    assert!(page.decisions.iter().all(|decision| {
        decision
            .request
            .scope
            .project()
            .is_some_and(|project| changed_membership.contains(&project))
    }));
}

fn create_inbox_project_scope(
    store: &Store,
    root_parent: &std::path::Path,
    index: usize,
) -> (ProjectId, SeatId, TaskId, TaskId, SeatId) {
    let project = ProjectId::new();
    let requester = SeatId::new();
    let task = TaskId::new();
    let item = TaskId::new();
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(project, &format!("Decision project {index}"), &root)
        .unwrap();
    store
        .create_seat(project, requester, "Requester", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Inbox work".to_owned(),
            outcome: "Answer the question".to_owned(),
            done_condition: "The choice is recorded".to_owned(),
            owner: requester,
        })
        .unwrap();
    super::ensure_test_seat(store, project, requester).unwrap();
    (project, requester, task, item, requester)
}

#[test]
fn bounded_reads_remain_indexed_with_fifty_thousand_matching_decision_events() {
    let (directory, store, project, requester, task, item, owner) = setup();
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: requester,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let message = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "Persisted response".into(),
        }],
    );
    store
        .append_transcript(run, hull_core::AttemptId::FIRST, &message)
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, requester, None)
        .unwrap();
    let question = request(project, requester, task, item);
    let decision = question.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection
        .execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<50000)
         INSERT INTO activity(at,project_id,seat_id,kind,ref_id,summary_json)
         SELECT ?1,?2,?3,'decision_routed',?4,'{}' FROM n",
            rusqlite::params![
                Timestamp::now().to_string(),
                project.to_string(),
                requester.to_string(),
                decision.to_string()
            ],
        )
        .unwrap();
    let matching: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM activity WHERE project_id IS ?1 AND ref_id=?2 AND kind LIKE 'decision_%'",
            rusqlite::params![project.to_string(), decision.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(matching, 50_001);
    let total: i64 = connection
        .query_row("SELECT COUNT(*) FROM activity", [], |row| row.get(0))
        .unwrap();
    assert_eq!(total, matching);
    let deep_cursor: i64 = connection.query_row(
        "SELECT id FROM activity WHERE project_id IS ?1 AND ref_id=?2 ORDER BY id ASC LIMIT 1 OFFSET 1000",
        rusqlite::params![project.to_string(), decision.to_string()], |row| row.get(0),
    ).unwrap();
    let mut expected_deep: Vec<u64> = connection.prepare(
        "SELECT id FROM activity WHERE project_id IS ?1 AND ref_id=?2 AND id<?3 ORDER BY id DESC LIMIT 20",
    ).unwrap().query_map(
        rusqlite::params![project.to_string(), decision.to_string(), deep_cursor],
        |row| row.get::<_, i64>(0),
    ).unwrap().map(|row| u64::try_from(row.unwrap()).unwrap()).collect();
    expected_deep.reverse();
    connection.execute(
        "INSERT INTO activity(id,at,project_id,seat_id,kind,ref_id,summary_json) VALUES(?1,?2,?3,?4,'decision_routed',?5,'{}')",
        rusqlite::params![i64::MAX, Timestamp::now().to_string(), project.to_string(), requester.to_string(), decision.to_string()],
    ).unwrap();
    let query = format!(
        "EXPLAIN QUERY PLAN {}",
        include_str!("../../src/decision/history_page.sql")
    );
    for before in [None, Some(i64::MAX), Some(deep_cursor)] {
        let plan: Vec<String> = connection
            .prepare(&query)
            .unwrap()
            .query_map(
                rusqlite::params![project.to_string(), decision.to_string(), before, 21],
                |row| row.get(3),
            )
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            plan.iter().any(|detail| detail
                .contains("SEARCH activity USING INDEX activity_by_project_reference")
                && detail.contains("project_id=?")
                && detail.contains("ref_id=?")
                && detail.contains("id<?")),
            "decision history must seek by project, decision and cursor: {plan:?}"
        );
        assert!(
            !plan.iter().any(|detail| detail.contains("USE TEMP B-TREE")),
            "decision history must page in index order: {plan:?}"
        );
    }
    drop(connection);

    // Timing is diagnostic only; each full call interval bounds mutex hold.
    let started = std::time::Instant::now();
    let transcript = store
        .transcript_page(Some(project), run, None, 20, 4096)
        .unwrap();
    let transcript_elapsed = started.elapsed();
    assert_eq!(transcript.records.len(), 1);
    assert_eq!(transcript.records[0].message, message);
    let started = std::time::Instant::now();
    let chat = store.completed_chat_history(project, requester).unwrap();
    let chat_elapsed = started.elapsed();
    assert_eq!(chat.len(), 1);
    assert_eq!(chat[0].1[0].message, message);
    let started = std::time::Instant::now();
    let away = store.away_policy().unwrap();
    let away_elapsed = started.elapsed();
    assert_eq!(away.mode, hull_core::PresenceMode::Present);
    let started = std::time::Instant::now();
    let page = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    let history_elapsed = started.elapsed();
    eprintln!(
        "50,002 matching decision events: transcript wall {transcript_elapsed:?}, chat wall {chat_elapsed:?}, away wall {away_elapsed:?}, history-page wall {history_elapsed:?}"
    );
    assert_eq!(page.items.len(), 20);
    assert_eq!(
        page.items.last().unwrap().id,
        u64::try_from(i64::MAX).unwrap()
    );
    assert!(page.next_before_id.is_some());
    assert!(page.items.windows(2).all(|pair| pair[0].id < pair[1].id));
    let deep_page = store
        .decision_history_page(
            &[project],
            false,
            Some(project),
            decision,
            Some(u64::try_from(deep_cursor).unwrap()),
            20,
        )
        .unwrap();
    assert_eq!(
        deep_page
            .items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        expected_deep
    );
    let older = store
        .decision_history_page(
            &[project],
            false,
            Some(project),
            decision,
            page.next_before_id,
            20,
        )
        .unwrap();
    assert_eq!(older.items.len(), 20);
    assert!(older.items.last().unwrap().id < page.items.first().unwrap().id);

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let transcript_store = store.clone();
    let transcript_barrier = barrier.clone();
    let transcript_reader = std::thread::spawn(move || {
        transcript_barrier.wait();
        let mut longest = std::time::Duration::ZERO;
        for _ in 0..8 {
            let started = std::time::Instant::now();
            let page = transcript_store
                .transcript_page(Some(project), run, None, 20, 4096)
                .unwrap();
            assert_eq!(page.records.len(), 1);
            longest = longest.max(started.elapsed());
        }
        longest
    });
    let chat_store = store.clone();
    let chat_barrier = barrier.clone();
    let chat_reader = std::thread::spawn(move || {
        chat_barrier.wait();
        let mut longest = std::time::Duration::ZERO;
        for _ in 0..8 {
            let started = std::time::Instant::now();
            let history = chat_store
                .completed_chat_history(project, requester)
                .unwrap();
            assert_eq!(history.len(), 1);
            longest = longest.max(started.elapsed());
        }
        longest
    });
    let away_store = store.clone();
    let away_barrier = barrier.clone();
    let away_reader = std::thread::spawn(move || {
        away_barrier.wait();
        let mut longest = std::time::Duration::ZERO;
        for _ in 0..8 {
            let started = std::time::Instant::now();
            assert_eq!(
                away_store.away_policy().unwrap().mode,
                hull_core::PresenceMode::Present
            );
            longest = longest.max(started.elapsed());
        }
        longest
    });
    let history_store = store.clone();
    let history_barrier = barrier.clone();
    let history_reader = std::thread::spawn(move || {
        history_barrier.wait();
        let mut longest = std::time::Duration::ZERO;
        for _ in 0..8 {
            let started = std::time::Instant::now();
            let page = history_store
                .decision_history_page(&[project], false, Some(project), decision, None, 20)
                .unwrap();
            assert_eq!(page.items.len(), 20);
            longest = longest.max(started.elapsed());
        }
        longest
    });
    let [transcript, chat, away, history] = [
        transcript_reader.join().unwrap(),
        chat_reader.join().unwrap(),
        away_reader.join().unwrap(),
        history_reader.join().unwrap(),
    ];
    eprintln!(
        "50,002 matching decision events, four readers x eight rounds: max call wall times, transcript {transcript:?}, chat {chat:?}, away {away:?}, decision history {history:?}"
    );
}
