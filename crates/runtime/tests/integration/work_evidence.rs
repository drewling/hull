use hull_core::{
    Actor, ArtifactRef, AttemptId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, Role, RunId, Scope, SeatId, TaskId, ToolOutcome, WorkOutcomeKind,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, ProviderRegistration, Runtime, RuntimeError, SeatMessageExecution,
    ShutdownMode, ToolRegistration, WorkEvidenceArtifactRead, WorkEvidenceArtifactSelection,
    WorkEvidenceArtifactUnavailableReason,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn admitted_work_completion_finishes_during_drain() {
    assert_outcome_during_drain(
        "project.complete_work",
        serde_json::json!({"result":"Finished"}),
    )
    .await;
}

#[tokio::test]
async fn admitted_work_cancellation_finishes_during_drain() {
    assert_outcome_during_drain(
        "project.cancel_work",
        serde_json::json!({"reason":"No longer needed"}),
    )
    .await;
}

async fn assert_outcome_during_drain(tool: &str, args: serde_json::Value) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![tool_turn("outcome", tool, args), text_turn("Done")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    let turn = start_turn(runtime.clone(), project, seat, task);
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| assert!(requests[1].messages.iter().flat_map(Message::content).any(|content|
        matches!(content, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))),
        "{tool} should succeed during Drain"));
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let snapshot = store.work_snapshot(project, task, 100).unwrap();
    if tool == "project.complete_work" {
        assert!(snapshot.completion.is_some());
    } else {
        assert!(snapshot.cancellation.is_some());
    }
}

fn start_turn(
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    start_turn_with_run(runtime, project, seat, task, RunId::new())
}

fn start_turn_with_run(
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    tokio::spawn(async move {
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from("primary"),
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Do work".into(),
                    }],
                )],
                None,
            )
            .await
    })
}

#[tokio::test]
async fn runtime_accepts_and_reads_more_than_32_verified_work_evidence_refs() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    let mut evidence = Vec::new();
    for index in 0..40 {
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: format!("evidence item {index}"),
            }],
        );
        evidence.push(
            runtime
                .write_work_evidence_artifact(project, RunId::new(), &message)
                .await
                .unwrap(),
        );
    }

    runtime
        .complete_work_with_evidence(project, task, seat, evidence.clone())
        .await
        .unwrap();
    assert!(runtime.work_snapshot(project, task, 32).await.is_err());
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(
        snapshot
            .evidence
            .iter()
            .map(|record| record.artifact.clone())
            .collect::<Vec<_>>(),
        evidence
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn generated_evidence_over_one_mebibyte_can_complete_work() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "a".repeat(1_048_577),
        }],
    );
    let evidence = runtime
        .write_work_evidence_artifact(project, RunId::new(), &message)
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .set_work_execution_input(project, task, 0, evidence.clone())
            .await,
        Err(hull_runtime::RuntimeError::ArtifactWrite)
    ));
    runtime
        .complete_work_with_evidence(project, task, seat, vec![evidence.clone()])
        .await
        .unwrap();
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Completed);
    assert_eq!(snapshot.evidence[0].artifact, evidence);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn ordinary_large_final_reply_completes_its_source_work() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let text = "a".repeat(1_048_577);
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(&text)]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    start_turn(runtime.clone(), project, seat, task)
        .await
        .unwrap()
        .unwrap();
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Completed);
    assert_eq!(snapshot.evidence.len(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn changed_missing_symlinked_or_other_project_evidence_is_rejected() {
    use std::io::{Seek, SeekFrom, Write};
    for failure in ["changed", "missing", "symlink", "wrong-project"] {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let runtime = fixture(
            &root,
            project,
            seat,
            task,
            Arc::new(ScriptedProvider::new(vec![])),
        )
        .await;
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "a".repeat(1_048_577),
            }],
        );
        let artifact_project = if failure == "wrong-project" {
            ProjectId::new()
        } else {
            project
        };
        let evidence = runtime
            .write_work_evidence_artifact(artifact_project, RunId::new(), &message)
            .await
            .unwrap();
        let path = root.path().join("artifacts").join(evidence.path.as_str());
        match failure {
            "changed" => {
                let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.seek(SeekFrom::End(-1)).unwrap();
                file.write_all(b"!").unwrap();
            }
            "missing" => std::fs::remove_file(&path).unwrap(),
            "wrong-project" => {}
            "symlink" => {
                let other = root.path().join("outside-artifacts");
                std::fs::rename(&path, &other).unwrap();
                std::os::unix::fs::symlink(other, &path).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            runtime
                .complete_work_with_evidence(project, task, seat, vec![evidence])
                .await,
            Err(hull_runtime::RuntimeError::ArtifactWrite)
        ));
        let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
        assert_eq!(snapshot.state, hull_core::TaskState::Pending);
        assert!(snapshot.evidence.is_empty());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn project_file_is_not_silently_accepted_as_completion_evidence() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("hello.txt"), b"Hi there!\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "bad-evidence",
            "project.complete_work",
            serde_json::json!({
                "result":"Created hello.txt", "evidence":[{"path":"hello.txt", "content_hash":ContentHash::sha256(b"Hi there!\n"), "media_type":"text/plain"}]
            }),
        ),
        tool_turn(
            "no-evidence",
            "project.complete_work",
            serde_json::json!({"result":"Created hello.txt", "evidence":[]}),
        ),
        text_turn("Completed"),
    ]));
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("primary"),
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Create the greeting".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        let schema = requests[0].tools.iter().find(|tool| tool.name == "project.complete_work").unwrap().schema.to_string();
        assert!(schema.contains("project files are not artifact references"));
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|content|
            matches!(content, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, message } if code == "invalid_work_evidence" && message.contains("project files")))));
    });
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    let outcome = snapshot
        .completion
        .expect("explicit empty-evidence retry must complete");
    assert!(outcome.evidence.is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn large_unverified_outcome_evidence_is_rejected_without_mutation() {
    for (tool, arguments) in oversized_outcome_calls() {
        assert_outcome_rejected(tool, arguments).await;
    }
}

fn oversized_outcome_calls() -> Vec<(&'static str, serde_json::Value)> {
    let evidence = serde_json::json!([{
        "path": "out.txt", "content_hash": ContentHash::sha256(b"out"), "media_type": "\\".repeat(40_000)
    }]);
    vec![
        (
            "project.complete_work",
            serde_json::json!({"result":"done", "evidence": evidence}),
        ),
        (
            "project.cancel_work",
            serde_json::json!({"reason":"done", "evidence": evidence}),
        ),
    ]
}

async fn assert_outcome_rejected(tool: &str, arguments: serde_json::Value) {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("oversized", tool, arguments),
        text_turn("No outcome recorded"),
    ]));
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    start_turn(runtime.clone(), project, seat, task)
        .await
        .unwrap()
        .unwrap();
    assert_outcome_tool_error(&provider, tool);
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert!(snapshot.completion.is_none() && snapshot.cancellation.is_none());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn assert_outcome_tool_error(provider: &ScriptedProvider, tool: &str) {
    provider.requests(|requests| {
        let schema = &requests[0]
            .tools
            .iter()
            .find(|schema| schema.name == tool)
            .unwrap()
            .schema;
        assert!(!schema.to_string().contains("\"maxItems\""));
        let errors = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    ToolOutcome::Error { code, message } => Some((code.clone(), message.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        let has_expected_error = errors
            .iter()
            .any(|(code, _)| code == "invalid_work_evidence");
        assert!(
            has_expected_error,
            "{tool} returned unexpected errors: {errors:?}"
        );
    });
}

#[tokio::test]
async fn completion_round_trips_large_text_through_bounded_pages() {
    assert_large_work_outcome_round_trips(
        "project.complete_work",
        "result",
        WorkOutcomeKind::Completion,
        40,
    )
    .await;
}

#[tokio::test]
async fn cancellation_round_trips_large_text_through_bounded_pages() {
    assert_large_work_outcome_round_trips(
        "project.cancel_work",
        "reason",
        WorkOutcomeKind::Cancellation,
        40,
    )
    .await;
}

#[tokio::test]
async fn completion_with_many_verified_artifacts_finishes_and_pages() {
    assert_large_work_outcome_round_trips(
        "project.complete_work",
        "result",
        WorkOutcomeKind::Completion,
        600,
    )
    .await;
}

#[tokio::test]
async fn cancellation_with_many_verified_artifacts_finishes_and_pages() {
    assert_large_work_outcome_round_trips(
        "project.cancel_work",
        "reason",
        WorkOutcomeKind::Cancellation,
        600,
    )
    .await;
}

struct LargeOutcomeExpectation {
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    run: RunId,
    kind: WorkOutcomeKind,
    text: String,
    evidence: Vec<ArtifactRef>,
}

async fn assert_large_work_outcome_round_trips(
    tool: &str,
    text_field: &str,
    kind: WorkOutcomeKind,
    evidence_count: usize,
) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let evidence_slot = Arc::new(Mutex::new(None::<Vec<ArtifactRef>>));
    let text_slot = Arc::new(Mutex::new(None::<String>));
    let provider = large_outcome_provider(tool, text_field, &evidence_slot, &text_slot);
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    let evidence = create_large_outcome_evidence(&runtime, project, evidence_count).await;
    if evidence_count > 500 {
        assert!(serde_json::to_vec(&evidence).unwrap().len() > 64 * 1024);
    }
    let text = "🧭".repeat(20_000);
    assert!(text.len() > 64 * 1024);
    *evidence_slot.lock().unwrap() = Some(evidence.clone());
    *text_slot.lock().unwrap() = Some(text.clone());
    let expected = LargeOutcomeExpectation {
        project,
        task,
        seat,
        run: RunId::new(),
        kind,
        text,
        evidence,
    };
    start_turn_with_run(runtime.clone(), project, seat, task, expected.run)
        .await
        .unwrap()
        .unwrap();
    assert_large_outcome_tool_succeeded(&provider, tool);
    let revision = collect_large_outcome_pages(&runtime, &expected).await;
    if evidence_count > 500 {
        assert!(matches!(
            runtime.work_snapshot(project, task, 100).await,
            Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::LimitExceeded
        ));
    } else {
        let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
        assert_large_outcome_snapshot(snapshot, &expected, revision);
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn large_outcome_provider(
    tool: &str,
    text_field: &str,
    evidence_slot: &Arc<Mutex<Option<Vec<ArtifactRef>>>>,
    text_slot: &Arc<Mutex<Option<String>>>,
) -> Arc<ScriptedProvider> {
    let evidence_slot = evidence_slot.clone();
    let text_slot = text_slot.clone();
    let tool = tool.to_owned();
    let text_field = text_field.to_owned();
    Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call_number, _messages: &[Message]| {
            if call_number > 0 {
                return text_turn("Done");
            }
            let evidence = evidence_slot.lock().unwrap().clone().unwrap();
            let text = text_slot.lock().unwrap().clone().unwrap();
            let arguments = if text_field == "result" {
                serde_json::json!({"result":text,"evidence":evidence})
            } else {
                serde_json::json!({"reason":text,"evidence":evidence})
            };
            tool_turn("large-outcome", tool.as_str(), arguments)
        },
    ))
}

async fn create_large_outcome_evidence(
    runtime: &Runtime,
    project: ProjectId,
    count: usize,
) -> Vec<ArtifactRef> {
    let mut evidence = Vec::new();
    for index in 0..count {
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: format!("evidence item {index}"),
            }],
        );
        evidence.push(
            runtime
                .write_work_evidence_artifact(project, RunId::new(), &message)
                .await
                .unwrap(),
        );
    }
    evidence
}

fn assert_large_outcome_tool_succeeded(provider: &ScriptedProvider, tool: &str) {
    provider.requests(|requests| {
        let schema = &requests[0]
            .tools
            .iter()
            .find(|item| item.name == tool)
            .unwrap()
            .schema;
        assert!(!schema.to_string().contains("65536 UTF-8 bytes"));
        assert!(!schema.to_string().contains("\"maxItems\""));
        assert!(
            requests[1]
                .messages
                .iter()
                .flat_map(Message::content)
                .any(|block| matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Success { .. })))
        );
    });
}

async fn collect_large_outcome_pages(runtime: &Runtime, expected: &LargeOutcomeExpectation) -> u64 {
    let mut cursor: Option<hull_core::WorkOutcomeCursor> = None;
    let mut recorded_text = String::new();
    let mut recorded_evidence = Vec::new();
    let mut revision = None;
    loop {
        let page = runtime
            .work_outcome_page(expected.project, expected.task, cursor)
            .await
            .unwrap()
            .expect("persisted outcome");
        assert_eq!(page.kind, expected.kind);
        assert_eq!(page.source_task, expected.task);
        assert_eq!(page.text_offset, recorded_text.len() as u64);
        assert_eq!(page.evidence_offset, recorded_evidence.len() as u64);
        assert!(page.text.len() <= hull_core::WORK_OUTCOME_TEXT_PAGE_BYTES);
        assert!(page.evidence.len() <= hull_core::WORK_OUTCOME_EVIDENCE_PAGE_SIZE);
        assert_eq!(page.total_text_bytes, expected.text.len() as u64);
        assert_eq!(page.total_evidence, expected.evidence.len() as u64);
        if let Some(previous_revision) = revision {
            assert_eq!(page.outcome_revision, previous_revision);
        } else {
            revision = Some(page.outcome_revision);
        }
        recorded_text.push_str(&page.text);
        recorded_evidence.extend(page.evidence);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(recorded_text, expected.text);
    assert_eq!(recorded_evidence, expected.evidence);
    revision.unwrap()
}

fn assert_large_outcome_snapshot(
    snapshot: hull_core::WorkSnapshot,
    expected: &LargeOutcomeExpectation,
    revision: u64,
) {
    match expected.kind {
        WorkOutcomeKind::Completion => {
            let outcome = snapshot.completion.unwrap();
            assert_eq!(outcome.revision, revision);
            assert_eq!(outcome.result, expected.text);
            assert_eq!(outcome.actor, Actor::Seat(expected.seat));
            assert_eq!(outcome.evidence, expected.evidence);
        }
        WorkOutcomeKind::Cancellation => {
            let outcome = snapshot.cancellation.unwrap();
            assert_eq!(outcome.revision, revision);
            assert_eq!(outcome.reason, expected.text);
            assert_eq!(outcome.actor, Actor::Seat(expected.seat));
            assert_eq!(outcome.source_run, expected.run);
            assert_eq!(outcome.source_attempt, AttemptId::FIRST);
            assert_eq!(outcome.evidence, expected.evidence);
        }
    }
}

#[tokio::test]
async fn verified_artifact_pages_reassemble_over_one_mebibyte() {
    let fixture = completed_evidence_fixture("λ".repeat(600_000)).await;
    assert!(fixture.expected_bytes.len() > 1_048_576);
    let mut cursor = None;
    let mut actual = Vec::with_capacity(fixture.expected_bytes.len());
    loop {
        let response = fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, cursor)
            .await
            .unwrap();
        let page = match response.0 {
            WorkEvidenceArtifactRead::Page(page) => page,
            WorkEvidenceArtifactRead::Unavailable(reason) => {
                panic!("unexpected unavailable evidence: {reason:?}");
            }
        };
        assert_eq!(page.byte_offset, u64::try_from(actual.len()).unwrap());
        assert_eq!(
            page.total_bytes,
            u64::try_from(fixture.expected_bytes.len()).unwrap()
        );
        assert!(page.bytes.len() <= 64 * 1024);
        actual.extend(page.bytes);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(actual, fixture.expected_bytes);
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn evidence_text_authenticates_all_pages_and_hides_serialization() {
    let text = "λ".repeat(600_000);
    let fixture = completed_evidence_fixture(text.clone()).await;
    assert_eq!(
        fixture
            .runtime
            .work_evidence_text(fixture.selection.project, fixture.selection)
            .await
            .unwrap(),
        (Some("Research seat".into()), text)
    );
    let other_open_project = ProjectId::new();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_text(other_open_project, fixture.selection)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::WorkNotAuthorized
    ));
    let path = fixture
        .root
        .path()
        .join("artifacts")
        .join(fixture.artifact.path.as_str());
    let mut tampered = fixture.expected_bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    std::fs::write(path, tampered).unwrap();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_text(fixture.selection.project, fixture.selection)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn evidence_text_accepts_verified_plain_text_and_rejects_binary() {
    let fixture = completed_evidence_fixture_with_media("text".into(), Some("text/plain")).await;
    let expected = String::from_utf8(fixture.expected_bytes.clone()).unwrap();
    assert_eq!(
        fixture
            .runtime
            .work_evidence_text(fixture.selection.project, fixture.selection)
            .await
            .unwrap(),
        (None, expected)
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let fixture =
        completed_evidence_fixture_with_media("binary".into(), Some("application/octet-stream"))
            .await;
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_text(fixture.selection.project, fixture.selection)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn artifact_pages_reject_forged_and_unauthorized_reads() {
    let fixture = completed_evidence_fixture("evidence".repeat(20_000)).await;
    let first = fixture
        .runtime
        .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None)
        .await
        .unwrap();
    let cursor = match first.0 {
        WorkEvidenceArtifactRead::Page(page) => page.next_cursor.expect("second page"),
        WorkEvidenceArtifactRead::Unavailable(reason) => {
            panic!("unexpected unavailable evidence: {reason:?}");
        }
    };
    let mut forged = cursor.clone();
    forged.byte_offset = forged.byte_offset.saturating_add(1);
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(
                &fixture.context,
                fixture.selection,
                Some(forged),
            )
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::InvalidContinuationCursor
    ));
    let unauthorized = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&unauthorized, fixture.selection, None,)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::WorkNotAuthorized
    ));
    let other_project = ProjectId::new();
    let other_root = fixture.root.path().join("other-project");
    std::fs::create_dir_all(&other_root).unwrap();
    fixture
        .runtime
        .create_project(other_project, "Other".into(), other_root)
        .await
        .unwrap();
    let cross_project_context =
        DecisionReadContext::for_local_user(vec![fixture.selection.project, other_project])
            .unwrap();
    let mut cross_project_selection = fixture.selection;
    cross_project_selection.project = other_project;
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(
                &cross_project_context,
                cross_project_selection,
                None,
            )
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn artifact_pages_reject_missing_references_and_stale_revisions() {
    let fixture = completed_evidence_fixture("evidence".repeat(20_000)).await;
    let first = fixture
        .runtime
        .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None)
        .await
        .unwrap();
    let cursor = match first.0 {
        WorkEvidenceArtifactRead::Page(page) => page.next_cursor.expect("second page"),
        WorkEvidenceArtifactRead::Unavailable(reason) => {
            panic!("unexpected unavailable evidence: {reason:?}");
        }
    };
    let mut missing = fixture.selection;
    missing.evidence_index = 1;
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, missing, None)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::WorkEvidenceMismatch
    ));
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE tasks SET outcome_revision=outcome_revision+1 WHERE id=?1",
            [fixture.selection.task.to_string()],
        )
        .unwrap();
    drop(connection);
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(
                &fixture.context,
                fixture.selection,
                Some(cursor),
            )
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::RevisionConflict
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn artifact_pages_fail_closed_when_content_or_proof_index_is_missing() {
    let fixture = completed_evidence_fixture("evidence".repeat(10_000)).await;
    let artifact_path = fixture
        .root
        .path()
        .join("artifacts")
        .join(fixture.artifact.path.as_str());
    let mut tampered = fixture.expected_bytes.clone();
    if let Some(first_byte) = tampered.first_mut() {
        *first_byte ^= 1;
    }
    std::fs::write(&artifact_path, tampered).unwrap();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None,)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    std::fs::write(&artifact_path, &fixture.expected_bytes).unwrap();
    std::fs::remove_file(&artifact_path).unwrap();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    std::fs::write(&artifact_path, &fixture.expected_bytes).unwrap();
    let commitment = fixture.artifact.integrity_commitment.as_ref().unwrap();
    let index_path = fixture
        .root
        .path()
        .join("artifacts")
        .join(".hull-artifact-integrity")
        .join(format!("{}.mtree", commitment.merkle_root));
    std::fs::remove_file(index_path).unwrap();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None,)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn evidence_without_commitment_stays_visible_but_is_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let bytes = b"uncommitted evidence";
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/uncommitted.txt")).unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some("text/plain".into()),
        integrity_commitment: None,
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "outcome",
            "project.complete_work",
            serde_json::json!({
                "result": "Completed with evidence without an integrity commitment",
                "evidence": [artifact.clone()],
            }),
        ),
        text_turn("Done"),
    ]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    let path = root.path().join("artifacts").join(artifact.path.as_str());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    start_turn(runtime.clone(), project, seat, task)
        .await
        .unwrap()
        .unwrap();
    let outcome = runtime
        .work_outcome_page(project, task, None)
        .await
        .unwrap()
        .expect("completed outcome");
    let selection = WorkEvidenceArtifactSelection {
        project,
        task,
        outcome_revision: outcome.outcome_revision,
        evidence_index: 0,
    };
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert!(matches!(
        runtime
            .work_evidence_artifact_page_for_user(&context, selection, None)
            .await,
        Ok((
            WorkEvidenceArtifactRead::Unavailable(
                WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment
            ),
            None
        ))
    ));
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(snapshot.completion.unwrap().evidence, vec![artifact]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
fn replace_single_outcome_reference(
    connection: &rusqlite::Connection,
    task: TaskId,
    evidence: &[ArtifactRef],
) {
    let [artifact] = evidence else {
        panic!("expected one fixture reference")
    };
    let json = serde_json::to_string(artifact).unwrap();
    let index = [
        1_u32.to_le_bytes(),
        u32::try_from(json.len()).unwrap().to_le_bytes(),
    ]
    .concat();
    connection
        .execute(
            "UPDATE tasks SET outcome_evidence_json=?1,outcome_evidence_index=?2 WHERE id=?3",
            rusqlite::params![format!("[{json}]"), index, task.to_string()],
        )
        .unwrap();
}

#[tokio::test]
async fn artifact_pages_reject_symlinked_paths_even_when_target_bytes_match() {
    let fixture = completed_evidence_fixture("symlink evidence".into()).await;
    let outside_directory = fixture.root.path().join("outside");
    std::fs::create_dir_all(&outside_directory).unwrap();
    std::fs::write(
        outside_directory.join("payload.json"),
        &fixture.expected_bytes,
    )
    .unwrap();
    let artifact_parent = fixture
        .root
        .path()
        .join("artifacts")
        .join(fixture.selection.project.to_string())
        .join("work-evidence");
    std::os::unix::fs::symlink(&outside_directory, artifact_parent.join("linked-evidence"))
        .unwrap();
    let unsafe_path = ProjectRelativePath::new(format!(
        "{}/work-evidence/linked-evidence/payload.json",
        fixture.selection.project
    ))
    .unwrap();
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    let evidence_json: String = connection
        .query_row(
            "SELECT outcome_evidence_json FROM tasks WHERE id=?1",
            [fixture.selection.task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let mut evidence: Vec<ArtifactRef> = serde_json::from_str(&evidence_json).unwrap();
    evidence.first_mut().unwrap().path = unsafe_path;
    replace_single_outcome_reference(&connection, fixture.selection.task, &evidence);
    drop(connection);
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unsupported_commitment_versions_are_unavailable_without_file_access() {
    let fixture = completed_evidence_fixture("future evidence".into()).await;
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    let evidence_json: String = connection
        .query_row(
            "SELECT outcome_evidence_json FROM tasks WHERE id=?1",
            [fixture.selection.task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let mut evidence: Vec<ArtifactRef> = serde_json::from_str(&evidence_json).unwrap();
    evidence
        .first_mut()
        .unwrap()
        .integrity_commitment
        .as_mut()
        .unwrap()
        .version = 2;
    replace_single_outcome_reference(&connection, fixture.selection.task, &evidence);
    drop(connection);
    let artifact_path = fixture
        .root
        .path()
        .join("artifacts")
        .join(fixture.artifact.path.as_str());
    std::fs::remove_file(artifact_path).unwrap();
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_artifact_page_for_user(&fixture.context, fixture.selection, None)
            .await,
        Ok((
            WorkEvidenceArtifactRead::Unavailable(
                WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion
            ),
            None
        ))
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct CompletedEvidenceFixture {
    root: tempfile::TempDir,
    runtime: Runtime,
    context: DecisionReadContext,
    selection: WorkEvidenceArtifactSelection,
    artifact: ArtifactRef,
    expected_bytes: Vec<u8>,
}

fn completion_provider(artifact: Arc<Mutex<Option<ArtifactRef>>>) -> Arc<ScriptedProvider> {
    let responder = move |call_number: usize, _messages: &[Message]| {
        if call_number == 0 {
            let artifact = artifact
                .lock()
                .unwrap()
                .clone()
                .expect("artifact is set before the turn starts");
            tool_turn(
                "outcome",
                "project.complete_work",
                serde_json::json!({"result":"Completed evidence fixture", "evidence":[artifact]}),
            )
        } else {
            text_turn("Done")
        }
    };
    Arc::new(ScriptedProvider::new(Vec::new()).with_responder(responder))
}

async fn completed_evidence_fixture(text: String) -> CompletedEvidenceFixture {
    completed_evidence_fixture_with_media(text, None).await
}

async fn completed_evidence_fixture_with_media(
    text: String,
    media_type: Option<&str>,
) -> CompletedEvidenceFixture {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let artifact_slot = Arc::new(Mutex::new(None));
    let provider = completion_provider(artifact_slot.clone());
    let runtime = fixture(&root, project, seat, task, provider).await;
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text }],
    )
    .with_sender_label("Research seat".into());
    let expected_bytes = serde_json::to_vec(&message).unwrap();
    let mut artifact = runtime
        .write_work_evidence_artifact(project, RunId::new(), &message)
        .await
        .unwrap();
    if let Some(media_type) = media_type {
        artifact.media_type = Some(media_type.to_owned());
    }
    *artifact_slot.lock().unwrap() = Some(artifact.clone());
    start_turn(runtime.clone(), project, seat, task)
        .await
        .unwrap()
        .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let outcome = runtime
        .work_outcome_page(project, task, None)
        .await
        .unwrap()
        .expect("completed outcome");
    CompletedEvidenceFixture {
        root,
        runtime,
        context,
        selection: WorkEvidenceArtifactSelection {
            project,
            task,
            outcome_revision: outcome.outcome_revision,
            evidence_index: 0,
        },
        artifact,
        expected_bytes,
    }
}

async fn fixture(
    root: &tempfile::TempDir,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![
            ToolRegistration::project_complete_work(project),
            ToolRegistration::project_cancel_work(project),
        ],
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Team".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Create greeting".into(), seat)
        .await
        .unwrap();
    runtime
}
