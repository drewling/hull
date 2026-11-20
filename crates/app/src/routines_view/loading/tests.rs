use super::*;
use hull_core::{CommandId, ProjectId, RoutineId, TaskId, WorkOutcomeCursor, WorkOutcomeKind};

#[derive(Clone, Copy)]
struct PageBinding {
    project: ProjectId,
    task: TaskId,
    revision: u64,
    total_text_bytes: u64,
}

fn context() -> (
    ProjectSelection,
    RoutineId,
    hull_core::RoutineLastRun,
    PageBinding,
) {
    let project = ProjectId::new();
    let routine = RoutineId::new();
    let task = TaskId::new();
    let last_run = hull_core::RoutineLastRun {
        project,
        routine,
        occurrence: hull_core::OccurrenceId::new(),
        task,
        run: hull_core::RunId::new(),
        state: hull_core::RoutineLastRunState::Ok,
        at: hull_core::Timestamp::now(),
    };
    (
        ProjectSelection::new(project, CommandId::new()),
        routine,
        last_run,
        PageBinding {
            project,
            task,
            revision: 3,
            total_text_bytes: 8_194,
        },
    )
}

fn outcome_page(
    binding: PageBinding,
    text_offset: u64,
    text: String,
    next_cursor: Option<WorkOutcomeCursor>,
) -> hull_core::WorkOutcomePage {
    hull_core::WorkOutcomePage {
        project: binding.project,
        task: binding.task,
        source_task: binding.task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: binding.revision,
        text,
        text_offset,
        total_text_bytes: binding.total_text_bytes,
        text_has_more: next_cursor.is_some(),
        evidence: Vec::new(),
        evidence_offset: 0,
        total_evidence: 0,
        evidence_has_more: false,
        next_cursor,
    }
}

fn page_request(
    selection: ProjectSelection,
    routine: RoutineId,
    last_run: hull_core::RoutineLastRun,
    cursor: WorkOutcomeCursor,
    text_offset: u64,
) -> DeclaredResultPageRequest {
    DeclaredResultPageRequest {
        selection,
        routine,
        last_run,
        outcome_revision: cursor.outcome_revision,
        text_offset,
        evidence_offset: 0,
        cursor,
    }
}

fn partial_declared_result() -> (DeclaredResultDetail, DeclaredResultPageRequest) {
    let (selection, routine, last_run, binding) = context();
    let cursor = WorkOutcomeCursor {
        project: binding.project,
        task: binding.task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: binding.revision,
        text_offset: 8_192,
        evidence_offset: 0,
    };
    let mut pages = initial_declared_result_pages(
        selection,
        routine,
        last_run,
        Some(outcome_page(
            binding,
            0,
            "x".repeat(8_192),
            Some(cursor.clone()),
        )),
    );
    let request = page_request(selection, routine, last_run, cursor, 8_192);
    pages.loading_more = true;
    (
        DeclaredResultDetail {
            selection,
            routine,
            last_run,
            load: DeclaredResultLoad::Loaded(Ok(pages)),
        },
        request,
    )
}

#[test]
fn routine_outcome_pages_preserve_exact_text_across_explicit_continuation() {
    let (selection, routine, last_run, binding) = context();
    let first_text = "x".repeat(8_192);
    let cursor = WorkOutcomeCursor {
        project: binding.project,
        task: binding.task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: binding.revision,
        text_offset: first_text.len() as u64,
        evidence_offset: 0,
    };
    let mut pages = initial_declared_result_pages(
        selection,
        routine,
        last_run,
        Some(outcome_page(
            binding,
            0,
            first_text.clone(),
            Some(cursor.clone()),
        )),
    );
    let request = page_request(selection, routine, last_run, cursor, 8_192);
    append_declared_result_page(
        &mut pages,
        &request,
        outcome_page(binding, 8_192, "yz".to_owned(), None),
    );

    assert_eq!(
        pages.value,
        DeclaredResultValue::Text(format!("{first_text}yz"))
    );
    assert_eq!(pages.next_cursor, None);
    assert!(pages.error.is_none());
}

#[test]
fn routine_outcome_revision_change_discards_accumulated_pages() {
    let (selection, routine, last_run, binding) = context();
    let first_text = "x".repeat(8_192);
    let cursor = WorkOutcomeCursor {
        project: binding.project,
        task: binding.task,
        kind: WorkOutcomeKind::Completion,
        outcome_revision: binding.revision,
        text_offset: first_text.len() as u64,
        evidence_offset: 0,
    };
    let mut pages = initial_declared_result_pages(
        selection,
        routine,
        last_run,
        Some(outcome_page(binding, 0, first_text, Some(cursor.clone()))),
    );
    let request = page_request(selection, routine, last_run, cursor, 8_192);
    let changed = PageBinding {
        revision: binding.revision + 1,
        ..binding
    };
    append_declared_result_page(
        &mut pages,
        &request,
        outcome_page(changed, 8_192, "yz".to_owned(), None),
    );

    assert_eq!(pages.value, DeclaredResultValue::Text(String::new()));
    assert_eq!(pages.error, Some(DeclaredResultPageError::Changed));
    assert_eq!(pages.next_cursor, None);
}

#[test]
fn revision_conflict_discards_routine_result_pages_but_transient_errors_preserve_them() {
    let (_, conflict) = crate::runtime_data::test_support::stale_continuation_conflicts();
    let (mut detail, request) = partial_declared_result();
    apply_declared_result_page_response(&mut detail, &request, Err(conflict));
    let DeclaredResultLoad::Loaded(Ok(pages)) = &detail.load else {
        panic!("the result remains available for an explicit reload");
    };
    assert_eq!(pages.error, Some(DeclaredResultPageError::Changed));
    assert!(matches!(&pages.value, DeclaredResultValue::Text(text) if text.is_empty()));
    assert!(pages.next_cursor.is_none() && pages.outcome_revision.is_none());
    assert!(!pages.loading_more);

    let (mut detail, request) = partial_declared_result();
    apply_declared_result_page_response(
        &mut detail,
        &request,
        Err(crate::runtime_data::ProjectLoadError::Busy),
    );
    let DeclaredResultLoad::Loaded(Ok(pages)) = &detail.load else {
        panic!("ordinary page failures preserve the loaded result");
    };
    assert_eq!(pages.error, Some(DeclaredResultPageError::Request));
    assert!(matches!(&pages.value, DeclaredResultValue::Text(text) if text.len() == 8_192));
    assert!(pages.next_cursor.is_some() && pages.outcome_revision.is_some());
    assert!(!pages.loading_more);
}
