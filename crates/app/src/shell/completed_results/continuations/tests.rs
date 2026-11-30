use super::*;

#[derive(Clone, Copy)]
struct TitleBinding {
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    revision: u64,
    total: u64,
}

#[derive(Clone, Copy)]
struct OutcomeBinding {
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    revision: u64,
    total: u64,
}

fn title_page(
    binding: TitleBinding,
    offset: u64,
    title: &str,
    next: Option<hull_core::ProjectTaskTitleCursor>,
) -> hull_core::ProjectTaskTitlePage {
    hull_core::ProjectTaskTitlePage {
        project: binding.project,
        task: binding.task,
        task_revision: binding.revision,
        byte_offset: offset,
        title: title.to_owned(),
        total_title_bytes: binding.total,
        has_more: next.is_some(),
        next_cursor: next,
    }
}

fn outcome_page(
    binding: OutcomeBinding,
    offset: u64,
    text: &str,
    next: Option<hull_core::WorkOutcomeCursor>,
) -> hull_core::WorkOutcomePage {
    hull_core::WorkOutcomePage {
        project: binding.project,
        task: binding.task,
        source_task: binding.task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: binding.revision,
        text: text.to_owned(),
        text_offset: offset,
        total_text_bytes: binding.total,
        text_has_more: next.is_some(),
        evidence: Vec::new(),
        evidence_offset: 0,
        total_evidence: 0,
        evidence_has_more: false,
        next_cursor: next,
    }
}

fn partial_title(project: hull_core::ProjectId, task: hull_core::TaskId) -> TitleContinuation {
    TitleContinuation {
        text: "partial title".to_owned(),
        total_bytes: Some(40),
        next: Some(hull_core::ProjectTaskTitleCursor {
            project,
            task,
            task_revision: 4,
            byte_offset: 13,
        }),
        loaded: true,
        ..TitleContinuation::default()
    }
}

fn partial_outcome(
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    evidence: hull_core::ArtifactRef,
) -> OutcomeContinuation {
    OutcomeContinuation {
        text: "partial outcome".to_owned(),
        total_text_bytes: Some(40),
        evidence: vec![evidence],
        total_evidence: Some(1),
        next: Some(hull_core::WorkOutcomeCursor {
            project,
            task,
            kind: WorkOutcomeKind::Completion,
            outcome_revision: 7,
            text_offset: 15,
            evidence_offset: 1,
        }),
        content: OutcomeContentState::Loaded,
        ..OutcomeContinuation::default()
    }
}

#[test]
fn title_pages_append_exact_text_and_reject_revision_changes() {
    let project = hull_core::ProjectId::new();
    let task = hull_core::TaskId::new();
    let binding = TitleBinding {
        project,
        task,
        revision: 4,
        total: 12,
    };
    let next = hull_core::ProjectTaskTitleCursor {
        project,
        task,
        task_revision: 4,
        byte_offset: 6,
    };
    let mut state = TitleContinuation::default();
    apply_title_page(
        &mut state,
        title_page(binding, 0, "first ", Some(next.clone())),
        ContinuationBinding {
            project,
            task,
            revision: 4,
        },
        0,
    );
    apply_title_page(
        &mut state,
        title_page(binding, 6, "second", None),
        ContinuationBinding {
            project,
            task,
            revision: 4,
        },
        6,
    );
    assert_eq!(state.text, "first second");
    assert!(state.loaded);

    let changed = TitleBinding {
        revision: 5,
        ..binding
    };
    apply_title_page(
        &mut state,
        title_page(changed, 0, "replacement", None),
        ContinuationBinding {
            project,
            task,
            revision: 4,
        },
        0,
    );
    assert!(state.text.is_empty());
    assert_eq!(state.error.as_deref(), Some(&ContinuationError::Changed));
}

#[test]
fn outcome_pages_append_exact_text_and_reject_wrong_sources() {
    let project = hull_core::ProjectId::new();
    let task = hull_core::TaskId::new();
    let binding = OutcomeBinding {
        project,
        task,
        revision: 7,
        total: 6,
    };
    let next = hull_core::WorkOutcomeCursor {
        project,
        task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: 7,
        text_offset: 3,
        evidence_offset: 0,
    };
    let mut state = OutcomeContinuation::default();
    apply_outcome_page(
        &mut state,
        outcome_page(binding, 0, "abc", Some(next.clone())),
        ContinuationBinding {
            project,
            task,
            revision: 7,
        },
        0,
        0,
    );
    apply_outcome_page(
        &mut state,
        outcome_page(binding, 3, "def", None),
        ContinuationBinding {
            project,
            task,
            revision: 7,
        },
        3,
        0,
    );
    assert_eq!(state.text, "abcdef");
    assert_eq!(state.content, OutcomeContentState::Loaded);

    let mut wrong_source = outcome_page(binding, 0, "wrong!", None);
    wrong_source.source_task = hull_core::TaskId::new();
    apply_outcome_page(
        &mut state,
        wrong_source,
        ContinuationBinding {
            project,
            task,
            revision: 7,
        },
        0,
        0,
    );
    assert!(state.text.is_empty());
    assert_eq!(state.error.as_deref(), Some(&ContinuationError::Changed));
}

#[test]
fn terminal_first_pages_are_accepted_for_short_titles_and_outcomes() {
    let project = hull_core::ProjectId::new();
    let task = hull_core::TaskId::new();
    let mut title = TitleContinuation::default();
    apply_title_page(
        &mut title,
        title_page(
            TitleBinding {
                project,
                task,
                revision: 4,
                total: 5,
            },
            0,
            "title",
            None,
        ),
        ContinuationBinding {
            project,
            task,
            revision: 4,
        },
        0,
    );
    assert_eq!(title.text, "title");
    assert!(title.loaded);
    assert!(title.next.is_none());
    assert_eq!(title.error, None);

    let mut outcome = OutcomeContinuation::default();
    apply_outcome_page(
        &mut outcome,
        outcome_page(
            OutcomeBinding {
                project,
                task,
                revision: 7,
                total: 7,
            },
            0,
            "result!",
            None,
        ),
        ContinuationBinding {
            project,
            task,
            revision: 7,
        },
        0,
        0,
    );
    assert_eq!(outcome.text, "result!");
    assert_eq!(outcome.content, OutcomeContentState::Loaded);
    assert!(outcome.next.is_none());
    assert_eq!(outcome.error, None);
}

#[test]
fn revision_conflicts_discard_partial_pages_but_other_errors_preserve_them() {
    let (title_conflict, outcome_conflict) =
        crate::runtime_data::test_support::stale_continuation_conflicts();
    assert!(title_conflict.is_revision_conflict());
    assert!(outcome_conflict.is_revision_conflict());
    let (project, task) = (hull_core::ProjectId::new(), hull_core::TaskId::new());
    let mut title = partial_title(project, task);
    apply_title_error(&mut title, &title_conflict);
    assert_eq!(title.error.as_deref(), Some(&ContinuationError::Changed));
    assert!(title.text.is_empty() && title.next.is_none() && !title.loaded);
    let mut title = partial_title(project, task);
    apply_title_error(&mut title, &crate::runtime_data::ProjectLoadError::Busy);
    assert_eq!(title.error.as_deref(), Some(&ContinuationError::Request));
    assert_eq!(title.text, "partial title");
    assert!(title.next.is_some() && title.loaded);

    let evidence = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new(format!("{project}/partial.txt")).unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"partial"),
        media_type: Some("text/plain".into()),
        integrity_commitment: None,
    };
    let mut outcome = partial_outcome(project, task, evidence.clone());
    apply_outcome_error(&mut outcome, &outcome_conflict);
    assert_eq!(outcome.error.as_deref(), Some(&ContinuationError::Changed));
    assert!(outcome.text.is_empty() && outcome.evidence.is_empty());
    assert!(outcome.next.is_none());
    assert_eq!(outcome.content, OutcomeContentState::NotLoaded);
    let mut outcome = partial_outcome(project, task, evidence.clone());
    apply_outcome_error(&mut outcome, &crate::runtime_data::ProjectLoadError::Busy);
    assert_eq!(outcome.error.as_deref(), Some(&ContinuationError::Request));
    assert_eq!(outcome.text, "partial outcome");
    assert_eq!(outcome.evidence, vec![evidence]);
    assert!(outcome.next.is_some());
    assert_eq!(outcome.content, OutcomeContentState::Loaded);
}
