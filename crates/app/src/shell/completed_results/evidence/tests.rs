use super::*;
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState,
    Scope, SeatId, TaskId,
};
use hull_runtime::{Runtime, ShutdownMode, Store};

struct CompletedEvidenceFixture {
    project: ProjectId,
    task: TaskId,
    artifact: hull_core::ArtifactRef,
    item: ProjectCompletedWorkItem,
}

fn create_project_work(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
) -> (ProjectId, SeatId, TaskId) {
    let project = ProjectId::new();
    let project_root = root.join(project.as_uuid().to_string());
    std::fs::create_dir_all(&project_root).expect("project root exists");
    executor
        .block_on(runtime.create_project(project, "Evidence pages".to_owned(), project_root))
        .expect("project is created");
    let owner = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            project,
            owner,
            "Evidence owner".to_owned(),
            "worker".to_owned(),
        ))
        .expect("work owner is created");
    let task = TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).expect("project scope is valid"),
            title: "Read bounded evidence".to_owned(),
            outcome: "The evidence is available".to_owned(),
            done_condition: "Pages are read independently".to_owned(),
            owner,
            source_revision: None,
        }))
        .expect("work is created");
    (project, owner, task)
}

fn message_with_utf8_character_at_chunk_boundary() -> Message {
    let message_id = MessageId::new();
    let base = Message::new(
        message_id,
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "HEAD-EVIDENCE-STARTéTAIL-EVIDENCE-END".to_owned(),
        }],
    );
    let base_bytes = serde_json::to_vec(&base).expect("base Message serializes");
    let character = "é".as_bytes();
    let base_offset = base_bytes
        .windows(character.len())
        .position(|window| window == character)
        .expect("base text contains the multibyte character");
    let boundary = usize::try_from(WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES)
        .expect("chunk size fits in usize")
        .saturating_sub(1);
    let padding = boundary
        .checked_sub(base_offset)
        .expect("message prefix ends before the page boundary");
    let text = format!(
        "HEAD-EVIDENCE-START{}éTAIL-EVIDENCE-END",
        "a".repeat(padding)
    );
    let message = Message::new(
        message_id,
        Role::Assistant,
        vec![ContentBlock::Text { text }],
    );
    let encoded = serde_json::to_vec(&message).expect("boundary Message serializes");
    let character_offset = encoded
        .windows(character.len())
        .position(|window| window == character)
        .expect("serialized Message contains the multibyte character");
    assert_eq!(character_offset, boundary);
    message
}

fn write_and_complete_evidence(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
) -> hull_core::ArtifactRef {
    let run = RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "test-route".to_owned(),
            model: "test-model".to_owned(),
        })
        .expect("running attempt is created");
    let message = message_with_utf8_character_at_chunk_boundary();
    let artifact = executor
        .block_on(runtime.write_work_evidence_artifact(project, run, &message))
        .expect("evidence artifact is written with its integrity commitment");
    store
        .declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            owner,
            "Completed evidence is readable".to_owned(),
            vec![artifact.clone()],
        )
        .expect("completed evidence reference is persisted");
    store
        .finish_run(run, RunState::Completed, owner, None)
        .expect("run is complete");
    artifact
}

fn completed_evidence_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    store: &Store,
) -> CompletedEvidenceFixture {
    let (project, owner, task) = create_project_work(root, executor, runtime);
    let artifact = write_and_complete_evidence(executor, runtime, store, project, owner, task);
    let items = executor
        .block_on(runtime.project_completed_work(
            project,
            hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE,
            0,
        ))
        .expect("completed work loads");
    let item = items.first().cloned().expect("completed work item exists");
    CompletedEvidenceFixture {
        project,
        task,
        artifact,
        item,
    }
}

async fn load_full_outcome(
    window: &mut gpui::VisualTestContext,
    results: &gpui::Entity<CompletedResults>,
    task: TaskId,
) {
    let button = window
        .debug_bounds("completed-result-outcome-more")
        .expect("full outcome action is visible");
    window.simulate_click(button.center(), gpui::Modifiers::default());
    window
        .condition(results, |results, _| {
            results
                .details
                .get(&task)
                .and_then(|detail| detail.outcome.as_ref())
                .is_some_and(|outcome| {
                    !outcome.loading
                        && outcome.content == OutcomeContentState::Loaded
                        && outcome.evidence.len() == 1
                })
        })
        .await;
}

async fn click_evidence_page(
    window: &mut gpui::VisualTestContext,
    results: &gpui::Entity<CompletedResults>,
    selector: &'static str,
    expect_next: bool,
) {
    let button = window
        .debug_bounds(selector)
        .expect("evidence page action is visible");
    window.simulate_click(button.center(), gpui::Modifiers::default());
    window
        .condition(results, |results, _| {
            results.evidence_artifact.as_ref().is_some_and(|state| {
                !state.loading && state.bytes.is_some() && state.next.is_some() == expect_next
            })
        })
        .await;
}

fn current_page(
    window: &mut gpui::VisualTestContext,
    results: &gpui::Entity<CompletedResults>,
) -> (u64, u64, Vec<u8>, Vec<u8>) {
    window.update(|_, cx| {
        let state = results.read(cx).evidence_artifact.as_ref().unwrap();
        (
            state.offset,
            state.total_bytes.unwrap(),
            state.bytes.as_ref().unwrap().clone(),
            state.utf8_carry.clone(),
        )
    })
}

fn assert_utf8_boundary_notice(window: &mut gpui::VisualTestContext) {
    let labels: Vec<_> = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .collect()
    });
    assert!(
        labels
            .iter()
            .any(|label| { label == "A UTF-8 character continues on the next evidence page." })
    );
    assert!(labels.iter().all(|label| !label.contains("invalid UTF-8")));
}

fn assert_evidence_page_visible_without_path(
    window: &mut gpui::VisualTestContext,
    artifact: &hull_core::ArtifactRef,
    offset: u64,
    page_length: u64,
    total: u64,
) {
    let start = offset.saturating_add(1);
    let end = offset.saturating_add(page_length);
    let expected = format!("Evidence bytes {start}–{end} of {total}.");
    let snapshots = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
    });
    assert!(
        snapshots
            .iter()
            .any(|snapshot| snapshot.label() == Some(expected.as_str()))
    );
    assert!(snapshots.iter().any(|snapshot| {
        snapshot
            .label()
            .is_some_and(|label| label.contains("éTAIL-EVIDENCE-END"))
    }));
    assert!(
        snapshots
            .iter()
            .all(|snapshot| { snapshot.label().is_none_or(|label| !label.contains('�')) })
    );
    assert!(snapshots.iter().all(|snapshot| {
        snapshot
            .label()
            .is_none_or(|label| !label.contains(artifact.path.as_str()))
    }));
}

#[test]
fn evidence_page_decoder_completes_split_utf8_and_reports_invalid_bytes() {
    let boundary = decode_evidence_text(&[], &[0xC3], true);
    assert_eq!(boundary.text, "");
    assert_eq!(boundary.carry_out.as_slice(), &[0xC3]);
    assert!(!boundary.invalid);

    let completed = decode_evidence_text(&boundary.carry_out, &[0xA9, b'x'], false);
    assert_eq!(completed.text, "éx");
    assert!(completed.carry_out.is_empty());
    assert!(!completed.invalid);

    let three_byte_boundary = decode_evidence_text(&[], &[0xF0, 0x9F, 0x92], true);
    assert_eq!(
        three_byte_boundary.carry_out.as_slice(),
        &[0xF0, 0x9F, 0x92]
    );
    assert!(!three_byte_boundary.invalid);
    let completed = decode_evidence_text(&three_byte_boundary.carry_out, &[0xA1], false);
    assert_eq!(completed.text, "💡");
    assert!(completed.carry_out.is_empty());
    assert!(!completed.invalid);

    let invalid = decode_evidence_text(&[], &[b'o', b'k', 0xFF], true);
    assert_eq!(invalid.text, "ok");
    assert!(invalid.carry_out.is_empty());
    assert!(invalid.invalid);
}

async fn assert_next_page_completes_split_utf8_without_previous_bytes(
    window: &mut gpui::VisualTestContext,
    results: &gpui::Entity<CompletedResults>,
    fixture: &CompletedEvidenceFixture,
    first_total: u64,
) {
    click_evidence_page(window, results, "completed-result-evidence-action", false).await;
    let (last_offset, total, last_bytes, last_carry) = current_page(window, results);
    assert_eq!(
        last_offset,
        u64::from(WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES)
    );
    assert_eq!(first_total, total);
    assert_eq!(last_carry.as_slice(), &"é".as_bytes()[..1]);
    assert!(last_carry.len() <= 3);
    let last_page_length =
        u64::try_from(last_bytes.len()).expect("bounded page length fits in u64");
    assert_eq!(last_offset + last_page_length, total);
    assert!(last_bytes.len() <= WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES as usize);
    let mut last_page_text = last_carry;
    last_page_text.extend_from_slice(&last_bytes);
    let last_text =
        String::from_utf8(last_page_text).expect("bounded carry completes the multibyte character");
    assert!(last_text.contains("éTAIL-EVIDENCE-END"));
    assert!(!last_text.contains("HEAD-EVIDENCE-START"));
    assert_evidence_page_visible_without_path(
        window,
        &fixture.artifact,
        last_offset,
        last_page_length,
        total,
    );
}

#[gpui::test]
async fn evidence_reference_reads_bounded_pages_without_accumulating_prior_bytes(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    let runtime = Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![])
        .expect("Runtime starts");
    let fixture = completed_evidence_fixture(root.path(), &executor, &runtime, &store);
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        fixture.project,
        "Evidence pages",
    );
    let selection = crate::runtime_data::ProjectSelection::new(fixture.project, CommandId::new());
    test_cx.update(crate::theme::init_test_app);
    let (results, window) = test_cx.add_window_view(|_, cx| {
        let mut results = CompletedResults::new(data.clone(), selection, cx);
        results.items = crate::project_home::ProjectHomeSection::Ready(vec![fixture.item.clone()]);
        results
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    load_full_outcome(window, &results, fixture.task).await;

    click_evidence_page(window, &results, "completed-result-evidence-action", true).await;
    let (first_offset, first_total, first_bytes, first_carry) = current_page(window, &results);
    assert_eq!(first_offset, 0);
    assert!(first_carry.is_empty());
    assert!(first_bytes.len() <= WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES as usize);
    assert!(first_total > u64::from(WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES));
    let boundary_error =
        std::str::from_utf8(&first_bytes).expect_err("first page ends inside a UTF-8 character");
    assert_eq!(boundary_error.valid_up_to(), first_bytes.len() - 1);
    assert_eq!(boundary_error.error_len(), None);
    assert_utf8_boundary_notice(window);

    assert_next_page_completes_split_utf8_without_previous_bytes(
        window,
        &results,
        &fixture,
        first_total,
    )
    .await;

    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after the App evidence action");
}
