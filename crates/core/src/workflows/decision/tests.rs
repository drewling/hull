use super::*;

fn request(constraints: Vec<DecisionConstraint>) -> DecisionRequest {
    let project = crate::ProjectId::new();
    let scope = Scope::new(project, None, None).unwrap();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: DecisionScope::Project(scope),
        created_at: Timestamp::now(),
        origin: DecisionOrigin {
            task: None,
            requester: crate::SeatId::new(),
        },
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Select a safe option".to_owned(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Continue".to_owned(),
            constraints,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn answer(request: &DecisionRequest, actor: Actor, origin: AnswerOrigin) -> DecisionAnswer {
    DecisionAnswer {
        decision: request.id,
        command: CommandId::new(),
        actor,
        origin,
        selected_option: request.response_options[0].id,
        payload: DecisionResponsePayload::Choose {
            value: DecisionValue::Text("continue".to_owned()),
        },
        proposal: None,
        note: Some("explanatory only".to_owned()),
    }
}

#[test]
fn host_decision_rejects_project_bound_work_and_file_references() {
    let mut decision = request(Vec::new());
    decision.scope = DecisionScope::Host;
    assert!(decision.validate().is_ok());

    decision.origin.task = Some(TaskId::new());
    assert_eq!(decision.validate(), Err(DecisionError::ScopeMismatch));
    decision.origin.task = None;
    decision.blocked.items.push(BlockedWorkItem {
        task: None,
        scope: Scope::of_project(ProjectId::new()),
        summary: "project work".into(),
    });
    assert_eq!(decision.validate(), Err(DecisionError::ScopeMismatch));
    decision.blocked.items.clear();
    decision.review_links.push(ReviewLink::ProjectFile {
        target: crate::ProjectRelativePath::new("file.txt").unwrap(),
        label: "file".into(),
    });
    assert_eq!(decision.validate(), Err(DecisionError::InvalidReviewLinks));
}

#[test]
fn answer_checks_typed_constraints_and_actor() {
    let request = request(vec![DecisionConstraint::AllowedValues(vec![
        DecisionValue::Text("stop".to_owned()),
    ])]);
    let user_answer = answer(&request, Actor::User, AnswerOrigin::Manual);
    assert_eq!(
        user_answer.validate_for(&request),
        Err(DecisionError::ResponseConstraintViolation)
    );

    let mut wrong_payload = answer(&request, Actor::User, AnswerOrigin::Manual);
    wrong_payload.payload = DecisionResponsePayload::Approve;
    assert_eq!(
        wrong_payload.validate_for(&request),
        Err(DecisionError::ResponseKindMismatch)
    );

    let other = Actor::Seat(crate::SeatId::new());
    let other_answer = answer(&request, other, AnswerOrigin::Manual);
    assert_eq!(
        other_answer.validate_for(&request),
        Err(DecisionError::NotCurrentHolder)
    );
}

#[test]
fn manual_answer_does_not_have_to_repeat_the_request_proposal_pin() {
    let mut request = request(Vec::new());
    let artifact = ArtifactRef {
        path: crate::ProjectRelativePath::new("proposals/answer.md").unwrap(),
        content_hash: crate::ContentHash::sha256(b"suggested answer"),
        media_type: Some("text/markdown".to_owned()),
    };
    request.proposal = Some(PinnedProposal {
        source_revision: SourceRevision::new(artifact.path.clone(), artifact.content_hash.clone()),
        artifact,
    });

    let mut answer = answer(&request, Actor::User, AnswerOrigin::Manual);
    assert!(answer.validate_for(&request).is_ok());

    answer.proposal = Some(PinnedProposal {
        artifact: ArtifactRef {
            path: crate::ProjectRelativePath::new("proposals/other.md").unwrap(),
            content_hash: crate::ContentHash::sha256(b"other proposal"),
            media_type: Some("text/markdown".to_owned()),
        },
        source_revision: SourceRevision::new(
            crate::ProjectRelativePath::new("proposals/other.md").unwrap(),
            crate::ContentHash::sha256(b"other proposal"),
        ),
    });
    assert_eq!(
        answer.validate_for(&request),
        Err(DecisionError::ProposalRevisionMismatch)
    );
}

#[test]
fn request_response_options_match_question_kind() {
    let mut request = request(Vec::new());
    request.question_kind = DecisionQuestionKind::ApproveAction;
    request.response_options[0].response = DecisionResponseKind::Approve;
    assert!(request.validate().is_ok());

    request.question_kind = DecisionQuestionKind::Choose;
    assert_eq!(
        request.validate(),
        Err(DecisionError::QuestionResponseMismatch)
    );
}

#[test]
fn automatic_answer_accepts_user_delegation_for_the_user() {
    let request = request(Vec::new());
    let mut answer = answer(
        &request,
        Actor::System,
        AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        },
    );
    assert!(answer.validate_for(&request).is_ok());
    answer.origin = AnswerOrigin::Automatic {
        delegating_authority: Actor::System,
    };
    assert_eq!(
        answer.validate_for(&request),
        Err(DecisionError::ActorNotAuthorized)
    );
}

#[test]
fn open_question_accepts_only_a_written_manual_answer() {
    let mut request = request(Vec::new());
    let mut answer = answer(&request, Actor::User, AnswerOrigin::Manual);
    request.response_options.clear();
    assert!(request.validate().is_ok());
    answer.selected_option = open_text_option_id(request.id);
    assert!(answer.validate_for(&request).is_ok());
    answer.origin = AnswerOrigin::Automatic {
        delegating_authority: Actor::User,
    };
    answer.actor = Actor::System;
    assert!(answer.validate_for(&request).is_ok());
    answer.origin = AnswerOrigin::Manual;
    answer.actor = Actor::User;
    answer.payload = DecisionResponsePayload::Choose {
        value: DecisionValue::Text(" ".into()),
    };
    assert_eq!(
        answer.validate_for(&request),
        Err(DecisionError::OptionNotAllowed)
    );
}

#[test]
fn approval_question_requires_an_explicit_choice() {
    let mut request = request(Vec::new());
    request.question_kind = DecisionQuestionKind::ApproveAction;
    request.response_options.clear();
    assert_eq!(request.validate(), Err(DecisionError::NoResponseOptions));
}

#[test]
fn review_links_require_safe_targets_and_exact_artifact_evidence() {
    let mut request = request(Vec::new());
    let artifact = ArtifactRef {
        path: crate::ProjectRelativePath::new("build/report.txt").unwrap(),
        content_hash: crate::ContentHash::sha256(b"verified report"),
        media_type: Some("text/plain".to_owned()),
    };
    request.evidence.push(artifact.clone());
    request.review_links = vec![
        ReviewLink::Url {
            label: "Issue".to_owned(),
            target: "https://example.com/issues/42".to_owned(),
        },
        ReviewLink::ProjectFile {
            label: "Plan".to_owned(),
            target: crate::ProjectRelativePath::new("docs/plan.md").unwrap(),
        },
        ReviewLink::Artifact {
            label: "Build report".to_owned(),
            target: artifact.clone(),
        },
    ];
    assert!(request.validate().is_ok());

    let serialized = serde_json::to_value(&request.review_links).unwrap();
    assert_eq!(serialized[0]["kind"], "url");
    assert_eq!(serialized[1]["kind"], "project_file");
    assert_eq!(serialized[2]["kind"], "artifact");

    request.review_links[0] = ReviewLink::Url {
        label: "Unsafe URL".to_owned(),
        target: "javascript:alert(1)".to_owned(),
    };
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    request.review_links[0] = ReviewLink::Url {
        label: "Issue".to_owned(),
        target: "https://example.com/issues/42".to_owned(),
    };
    let mut changed_artifact = artifact.clone();
    changed_artifact.content_hash = crate::ContentHash::sha256(b"changed report");
    request.review_links[2] = ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: changed_artifact,
    };
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    let mut changed_artifact = artifact.clone();
    changed_artifact.path = crate::ProjectRelativePath::new("build/other-report.txt").unwrap();
    request.review_links[2] = ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: changed_artifact,
    };
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    let mut changed_artifact = artifact.clone();
    changed_artifact.media_type = Some("application/pdf".to_owned());
    request.review_links[2] = ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: changed_artifact,
    };
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    request.review_links[2] = ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: artifact.clone(),
    };
    request.evidence.push(artifact);
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));
}

#[test]
fn review_links_reject_duplicates_credentials_and_unbounded_values() {
    let mut request = request(Vec::new());
    let issue = ReviewLink::Url {
        label: "Issue".to_owned(),
        target: "https://example.com/issues/42".to_owned(),
    };

    request.review_links = vec![issue.clone(), issue];
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    request.review_links = (0..9)
        .map(|index| ReviewLink::Url {
            label: format!("Issue {index}"),
            target: format!("https://example.com/issues/{index}"),
        })
        .collect();
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    request.review_links = vec![ReviewLink::Url {
        label: "x".repeat(129),
        target: "https://example.com/review".to_owned(),
    }];
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    request.review_links = vec![ReviewLink::Url {
        label: "Credentials".to_owned(),
        target: "https://user@example.com/review".to_owned(),
    }];
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

    request.review_links = vec![ReviewLink::Url {
        label: "Long target".to_owned(),
        target: format!("https://example.com/{}", "x".repeat(2_048)),
    }];
    assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));
}

#[test]
fn review_links_are_required_in_serialized_decision_requests() {
    let request = request(Vec::new());
    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["review_links"], serde_json::json!([]));

    let mut without_review_links = encoded;
    let removed = without_review_links
        .as_object_mut()
        .unwrap()
        .remove("review_links");
    assert!(removed.is_some());
    assert!(serde_json::from_value::<DecisionRequest>(without_review_links).is_err());
}
