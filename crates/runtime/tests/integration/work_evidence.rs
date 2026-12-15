use hull_core::{
    Actor, ArtifactRef, AttemptId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, Role, RunId, Scope, SeatId, TaskId, ToolOutcome, WorkOutcomeKind,
};
use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeError, SeatMessageExecution, ShutdownMode,
    ToolRegistration, WorkEvidenceArtifactSelection,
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

async fn assert_outcome_during_drain(tool: &str, args: serde_json::Value) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![tool_turn("outcome", tool, args)])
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
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let snapshot = store.work_snapshot(project, task, 100).unwrap();
    if tool == "project.complete_work" {
        assert!(snapshot.completion.is_some());
    } else {
        assert!(snapshot.cancellation.is_some());
    }
}

#[tokio::test]
async fn a_blank_final_answer_leaves_the_assignment_open_with_a_reason() {
    let blank_scripts = [
        vec![Ok(ProviderEvent::Completed)],
        text_turn("  \n"),
        vec![
            Ok(ProviderEvent::ReasoningSummaryDelta("thinking".into())),
            Ok(ProviderEvent::Completed),
        ],
    ];
    for script in blank_scripts {
        let root = tempfile::tempdir().unwrap();
        let (project, seat, task, run) =
            (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
        let provider = Arc::new(ScriptedProvider::new(vec![script]));
        let runtime = fixture(&root, project, seat, task, provider).await;
        let result = start_turn_with_run(runtime.clone(), project, seat, task, run)
            .await
            .unwrap();
        assert!(matches!(result, Err(RuntimeError::EmptyResponse)));
        let record = runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.state, hull_core::RunState::Failed);
        assert!(record.error.unwrap().contains("without an answer"));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        let store = Store::open(root.path().join("hull.sqlite")).unwrap();
        let snapshot = store.work_snapshot(project, task, 100).unwrap();
        assert!(snapshot.completion.is_none());
        assert_eq!(snapshot.state, hull_core::TaskState::Pending);
    }
}

#[tokio::test]
async fn an_explicit_completion_survives_a_blank_final_answer() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "outcome",
            "project.complete_work",
            serde_json::json!({"result":"Finished"}),
        ),
        text_turn(" "),
    ]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    start_turn_with_run(runtime.clone(), project, seat, task, run)
        .await
        .unwrap()
        .unwrap();
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Completed);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    assert!(
        store
            .work_snapshot(project, task, 100)
            .unwrap()
            .completion
            .is_some()
    );
}

#[tokio::test]
async fn a_successful_run_and_its_automatic_task_completion_agree_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("All done")]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    start_turn_with_run(runtime.clone(), project, seat, task, run)
        .await
        .unwrap()
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let snapshot = store.work_snapshot(project, task, 100).unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Completed);
    assert_eq!(snapshot.evidence.len(), 1);
}

#[tokio::test]
async fn work_blocked_before_commit_stays_blocked_while_the_run_completes() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Waiting on input")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = fixture(&root, project, seat, task, provider).await;
    let turn = start_turn_with_run(runtime.clone(), project, seat, task, run);
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    runtime
        .block_work(project, task, seat, "Needs a credential".into())
        .await
        .unwrap();
    release.notify_one();
    turn.await.unwrap().unwrap();
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Completed);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let snapshot = store.work_snapshot(project, task, 100).unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Pending);
    assert!(snapshot.completion.is_none());
}

#[tokio::test]
async fn a_missing_attachment_fails_only_its_own_turn_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Back to work")]));
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    let attachment = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/missing.png")).unwrap(),
        content_hash: ContentHash::sha256(b"missing"),
        media_type: Some("image/png".into()),
    };
    let task = TaskId::new();
    let input = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: "Look at this".into(),
            },
            ContentBlock::Image {
                artifact: attachment,
            },
        ],
    )];
    runtime
        .create_task_with_input(project, task, "Look at this".into(), seat, input.clone())
        .await
        .unwrap();
    let result = runtime
        .generate(
            seat,
            SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("primary"),
                max_output_tokens: Some(128),
            },
            input,
            None,
        )
        .await;
    assert!(matches!(result, Err(RuntimeError::AttachmentUnavailable)));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = fixture_reopen(&root, project, provider.clone()).await;
    let record = reopened
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Failed);
    assert!(record.error.unwrap().contains("Attach it again"));
    assert_eq!(provider.request_count(), 0);
    let next = TaskId::new();
    reopened
        .create_task(project, next, "Continue".into(), seat)
        .await
        .unwrap();
    start_turn(reopened.clone(), project, seat, next)
        .await
        .unwrap()
        .unwrap();
    provider.requests(|requests| {
        assert_eq!(requests.len(), 1);
        let history = requests[0]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(history.contains("Earlier attachment unavailable"));
        assert!(history.contains("Look at this"));
        assert!(history.contains("Do work"));
    });
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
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
async fn completion_with_many_verified_artifacts_finishes_and_pages() {
    assert_large_work_outcome_round_trips(
        "project.complete_work",
        "result",
        WorkOutcomeKind::Completion,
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
async fn evidence_text_verifies_the_content_hash_and_hides_serialization() {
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
#[cfg(unix)]
fn replace_single_outcome_reference(
    connection: &rusqlite::Connection,
    task: TaskId,
    evidence: &[ArtifactRef],
) {
    let [artifact] = evidence else {
        panic!("expected one fixture reference")
    };
    connection
        .execute(
            "UPDATE task_outcome_evidence SET artifact_json=?1 WHERE task_id=?2 AND kind='completion' AND ordinal=0",
            rusqlite::params![serde_json::to_string(artifact).unwrap(), task.to_string()],
        )
        .unwrap();
}

#[tokio::test]
async fn evidence_text_rejects_symlinked_paths_even_when_target_bytes_match() {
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
    let connection = rusqlite::Connection::open(fixture.root.path().join("hull.sqlite")).unwrap();
    let evidence_json: String = connection
        .query_row(
            "SELECT artifact_json FROM task_outcome_evidence WHERE task_id=?1 AND kind='completion' AND ordinal=0",
            [fixture.selection.task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let mut evidence: Vec<ArtifactRef> = vec![serde_json::from_str(&evidence_json).unwrap()];
    evidence.first_mut().unwrap().path = unsafe_path;
    replace_single_outcome_reference(&connection, fixture.selection.task, &evidence);
    drop(connection);
    assert!(matches!(
        fixture
            .runtime
            .work_evidence_text(fixture.selection.project, fixture.selection)
            .await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct CompletedEvidenceFixture {
    root: tempfile::TempDir,
    runtime: Runtime,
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
    let outcome = runtime
        .work_outcome_page(project, task, None)
        .await
        .unwrap()
        .expect("completed outcome");
    CompletedEvidenceFixture {
        root,
        runtime,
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
    let runtime = Runtime::open_with_tools(
        root.path(),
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
    .await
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

async fn fixture_reopen(
    root: &tempfile::TempDir,
    project: ProjectId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            route,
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
        vec![ToolRegistration::project_complete_work(project)],
        None,
    )
    .await
    .unwrap()
}
