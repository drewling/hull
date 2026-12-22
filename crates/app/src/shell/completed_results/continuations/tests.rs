use super::*;

#[derive(Clone, Copy)]
struct OutcomeBinding {
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    revision: u64,
    total: u64,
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

    // A stale continuation must not append its first page after a newer request already did.
    apply_outcome_page(
        &mut state,
        outcome_page(binding, 0, "abc", Some(next)),
        ContinuationBinding {
            project,
            task,
            revision: 7,
        },
        0,
        0,
    );
    assert_eq!(state.error.as_deref(), Some(&ContinuationError::Changed));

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
fn a_refresh_keeps_loaded_detail_only_for_unchanged_results() {
    let item = |task, task_revision| hull_core::ProjectCompletedWorkItem {
        scope: hull_core::Scope::of_project(hull_core::ProjectId::new()),
        latest_delivery: hull_core::Timestamp::now(),
        task,
        task_revision,
        title: "Result".into(),
        title_truncated: false,
        accepted_at: None,
        outcome_revision: Some(1),
        result_preview: None,
        result_preview_has_more: false,
        delivered_by: None,
        path_context: None,
    };
    let page = |items| hull_runtime::ProjectCompletedWorkPage {
        items,
        next_offset: None,
        summaries: Vec::new(),
    };
    let (kept, revised) = (hull_core::TaskId::new(), hull_core::TaskId::new());
    let mut details = std::collections::HashMap::from([
        (kept, super::super::CompletedWorkDetail::default()),
        (revised, super::super::CompletedWorkDetail::default()),
    ]);
    super::super::keep_unchanged_details(
        &mut details,
        &page(vec![item(kept, 1), item(revised, 1)]),
        &page(vec![item(revised, 2), item(kept, 1)]),
    );
    assert_eq!(details.keys().copied().collect::<Vec<_>>(), [kept]);
}

#[test]
fn outcome_revision_conflicts_discard_partial_pages_but_other_errors_preserve_them() {
    let outcome_conflict = crate::runtime_data::test_support::stale_outcome_conflict();
    assert!(outcome_conflict.is_revision_conflict());
    let (project, task) = (hull_core::ProjectId::new(), hull_core::TaskId::new());
    let evidence = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new(format!("{project}/partial.txt")).unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"partial"),
        media_type: Some("text/plain".into()),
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
