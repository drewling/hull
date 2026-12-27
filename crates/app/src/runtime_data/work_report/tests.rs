use super::*;

fn outcome_page(
    (project, task): (ProjectId, TaskId),
    offset: u64,
    text: &str,
    more: bool,
) -> WorkOutcomePage {
    let end = offset + text.len() as u64;
    WorkOutcomePage {
        project,
        task,
        source_task: task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: 7,
        text: text.to_owned(),
        text_offset: offset,
        total_text_bytes: 6,
        text_has_more: more,
        evidence: Vec::new(),
        evidence_offset: 0,
        total_evidence: 0,
        evidence_has_more: false,
        next_cursor: more.then_some(hull_core::WorkOutcomeCursor {
            project,
            task,
            kind: WorkOutcomeKind::Completion,
            outcome_revision: 7,
            text_offset: end,
            evidence_offset: 0,
        }),
    }
}

#[test]
fn report_pages_append_exact_text_and_reject_wrong_sources() {
    let owner = (ProjectId::new(), TaskId::new());
    let mut pages = ReportPages::new(owner.0, owner.1, Some(7));
    assert!(
        pages
            .push(outcome_page(owner, 0, "abc", true))
            .unwrap()
            .is_some()
    );
    assert_eq!(pages.push(outcome_page(owner, 3, "def", false)), Ok(None));
    assert_eq!(pages.report.text, "abcdef");

    // A repeated first page must not append again.
    assert_eq!(
        pages.push(outcome_page(owner, 0, "abc", true)),
        Err(ReportError::Changed)
    );
    let mut wrong_source = outcome_page(owner, 0, "wrong!", false);
    wrong_source.source_task = TaskId::new();
    assert_eq!(
        ReportPages::new(owner.0, owner.1, None).push(wrong_source),
        Err(ReportError::Unlinked)
    );
    let outdated = outcome_page(owner, 0, "abcdef", false);
    assert_eq!(
        ReportPages::new(owner.0, owner.1, Some(8)).push(outdated),
        Err(ReportError::Changed)
    );
}

#[test]
fn only_a_revision_conflict_reads_as_changed() {
    let conflict = crate::runtime_data::test_support::stale_outcome_conflict();
    assert_eq!(ReportError::from(&conflict), ReportError::Changed);
    assert_eq!(
        ReportError::from(&ProjectLoadError::Busy),
        ReportError::Request
    );
}
