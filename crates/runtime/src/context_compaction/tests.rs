use super::checkpoint_admission::{
    CheckpointCandidate, NewCheckpointInput, SummaryCheckpoint, checkpoint_relative_path,
    read_admitted_summary_candidates,
};
use super::{
    CompactionLimits, CountRequest, SplitRequest, count_request_input, covered_summary_projection,
    prune_old_tool_outputs, split_at_complete_tool_groups, split_for_compaction,
};
use crate::{ContextSourceCause, RuntimeError};
use futures_util::stream;
use hull_core::{
    AttemptId, ContentBlock, ContentHash, EffectId, Generation, Message, MessageId, ProjectId,
    ProjectRelativePath, Role, RunId, SeatId, ToolCall, ToolOutcome, ToolResult,
};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
    ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_store::ContextCheckpointAdmission;
use serde_json::json;
use std::{collections::BTreeSet, fs, sync::Arc};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct CountingProvider {
    started: Option<Arc<Notify>>,
}

impl Provider for CountingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let started = self.started.clone();
        Box::pin(async move {
            if let Some(started) = started {
                started.notify_one();
                std::future::pending::<()>().await;
            }
            let characters = request
                .messages()
                .iter()
                .flat_map(Message::content)
                .map(|block| match block {
                    ContentBlock::Text { text } => text.chars().count(),
                    _ => 0,
                })
                .sum::<usize>();
            u32::try_from(characters).map_err(|_| ProviderError::InvalidRequest)
        })
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter([Ok(ProviderEvent::Completed)])) as ProviderStream)
        })
    }
}

fn count_route() -> Route {
    Route::new(
        RouteId::from("count-test"),
        ProviderId::from("count-test"),
        "https://count.example/v1",
        "fake-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    )
}

fn text_message(text: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

#[test]
fn covered_summary_replaces_only_a_prefix_with_a_known_boundary() {
    let first = text_message("oldest");
    let covered_through = text_message("covered through");
    let summary = text_message("summary").with_covered_up_to(covered_through.id());
    let recent = text_message("recent");
    let projected =
        covered_summary_projection(&[first, covered_through, summary.clone(), recent.clone()]);
    assert_eq!(
        projected.iter().map(Message::id).collect::<Vec<_>>(),
        vec![summary.id(), recent.id()]
    );

    let stale = text_message("stale summary").with_covered_up_to(MessageId::new());
    let history = vec![recent, stale];
    assert_eq!(covered_summary_projection(&history), history);
}

#[test]
fn model_budget_uses_published_limits_and_explicit_unknown_fallback() {
    let known = CompactionLimits::for_model("claude-haiku-5-5", Some(2_000));
    assert_eq!(known.context_window, 1_000_000);
    assert_eq!(known.output_reserve, 2_000);
    assert!(known.budget(981_000).needs_compaction);

    let unknown = CompactionLimits::for_model("custom", None);
    assert_eq!(unknown.context_window, 32_000);
    assert_eq!(unknown.output_reserve, 20_000);
    assert_eq!(unknown.max_output, 20_000);
}

#[tokio::test]
async fn split_uses_provider_count_and_keeps_recent_history_under_target() {
    let history = (0..8)
        .map(|index| text_message(&format!("message-{index}")))
        .collect::<Vec<_>>();
    let route = count_route();
    let split = split_for_compaction(
        SplitRequest {
            count: CountRequest {
                adapter: Arc::new(CountingProvider { started: None }),
                route,
                messages: Vec::new(),
                tools: Vec::new(),
                max_output_tokens: None,
                effort: None,
            },
            protected_context: vec![text_message("system")],
            history: history.clone(),
            prompt_history: history,
            recent_token_target: 24,
        },
        CancellationToken::new(),
    )
    .await
    .expect("count succeeds")
    .expect("provider count is supported");

    assert_eq!(split.1.len(), 2);
    assert_eq!(split.0.len(), 6);
}

#[tokio::test]
async fn cancellation_interrupts_provider_preflight_promptly() {
    let started = Arc::new(Notify::new());
    let cancellation = CancellationToken::new();
    let count = count_request_input(
        CountRequest {
            adapter: Arc::new(CountingProvider {
                started: Some(started.clone()),
            }),
            route: count_route(),
            messages: vec![text_message("history")],
            tools: Vec::new(),
            max_output_tokens: None,
            effort: None,
        },
        cancellation.clone(),
    );
    let task = tokio::spawn(count);
    started.notified().await;
    cancellation.cancel();

    assert!(matches!(
        task.await.expect("count task joins"),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
}

#[test]
fn project_instruction_error_retains_io_source_without_exposing_its_text() {
    let error = RuntimeError::ContextSourceUnavailableCause(ContextSourceCause::new(
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "private project path"),
    ));
    let display = error.to_string();
    let debug = format!("{error:?}");
    let source = std::error::Error::source(&error).expect("typed cause retained");
    let io_source = std::error::Error::source(source).expect("underlying I/O error retained");

    assert_eq!(
        display,
        "project instructions could not be read from the registered project root"
    );
    assert!(!debug.contains("private project path"));
    assert!(io_source.is::<std::io::Error>());
}

#[test]
fn projection_keeps_native_tool_call_and_result_in_the_same_suffix() {
    let call = ToolCall::new(hull_core::ToolCallId::new(), "inspect", json!({"p":"x"})).unwrap();
    let result = ToolResult::new(call.id(), None, ToolOutcome::Cancelled);
    let messages = vec![
        text_message("old"),
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ),
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(result)],
        ),
    ];
    let (older, recent) = split_at_complete_tool_groups(&messages, 1);
    assert_eq!(older.len(), 1);
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].role(), Role::Assistant);
    assert_eq!(recent[1].role(), Role::Tool);
}

#[test]
fn pruning_changes_only_prompt_copy_and_preserves_effect_and_call_ids() {
    let call_id = hull_core::ToolCallId::new();
    let effect_id = EffectId::new();
    let output = "x".repeat(2_100);
    let mut messages = vec![Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            call_id,
            Some(effect_id),
            ToolOutcome::Success {
                content: vec![ContentBlock::Text { text: output }],
            },
        ))],
    )];
    prune_old_tool_outputs(&mut messages);
    let ContentBlock::ToolResult(result) = &messages[0].content()[0] else {
        panic!("tool result retained")
    };
    assert_eq!(result.call_id(), call_id);
    assert_eq!(result.effect_id(), Some(effect_id));
    let ToolOutcome::Success { content } = result.outcome() else {
        panic!("successful output retained")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("text output retained")
    };
    assert!(text.ends_with("\n[truncated]"));
}

#[test]
fn admitted_legacy_checkpoint_path_remains_readable() {
    let directory = tempfile::tempdir().expect("temporary artifact directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let history = vec![text_message("legacy durable source")];
    let candidate = checkpoint_candidate(project, seat, Generation::FIRST, &history, "summary");
    let legacy_relative = ProjectRelativePath::new(format!(
        "context-compaction/{project}/{seat}/{}.json",
        candidate.content_hash
    ))
    .expect("valid legacy relative path");
    let bytes = serde_json::to_vec(&candidate.checkpoint).expect("checkpoint serialization");
    crate::write_private_artifact_beneath(directory.path(), &legacy_relative, &bytes)
        .expect("legacy immutable checkpoint write");

    let loaded =
        read_admitted_summary_candidates(directory.path(), &[checkpoint_admission(&candidate, 1)])
            .expect("admitted legacy checkpoint load");

    assert_eq!(loaded, vec![candidate]);
}

#[cfg(unix)]
#[test]
fn valid_legacy_copy_survives_unsafe_current_checkpoint_path() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("temporary artifact directory");
    let outside = tempfile::tempdir().expect("outside directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let history = vec![text_message("legacy durable source")];
    let candidate = checkpoint_candidate(project, seat, Generation::FIRST, &history, "summary");
    let legacy_relative = ProjectRelativePath::new(format!(
        "context-compaction/{project}/{seat}/{}.json",
        candidate.content_hash
    ))
    .expect("valid legacy relative path");
    let bytes = serde_json::to_vec(&candidate.checkpoint).expect("checkpoint serialization");
    crate::write_private_artifact_beneath(directory.path(), &legacy_relative, &bytes)
        .expect("legacy immutable checkpoint write");
    symlink(outside.path(), directory.path().join("seats"))
        .expect("unsafe current checkpoint path");

    let loaded =
        read_admitted_summary_candidates(directory.path(), &[checkpoint_admission(&candidate, 1)])
            .expect("verified legacy copy remains usable");

    assert_eq!(loaded, vec![candidate]);
}

#[cfg(unix)]
#[test]
fn checkpoint_writer_rejects_a_symlinked_seat_directory() {
    use std::os::unix::fs::symlink;

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let outside = tempfile::tempdir().expect("outside directory");
    symlink(outside.path(), artifact_root.path().join("seats"))
        .expect("symlink artifact seat directory");
    let relative = ProjectRelativePath::new(format!(
        "seats/{}/{}/continuity/checkpoint.json",
        ProjectId::new(),
        SeatId::new()
    ))
    .expect("valid internal relative path");

    assert!(
        crate::write_private_artifact_beneath(artifact_root.path(), &relative, b"summary").is_err()
    );
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn checkpoint_writer_restricts_each_created_directory_to_owner() {
    use std::os::unix::fs::PermissionsExt;

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let relative =
        ProjectRelativePath::new(format!("seats/{project}/{seat}/continuity/checkpoint.json"))
            .expect("valid internal relative path");

    crate::write_private_artifact_beneath(artifact_root.path(), &relative, b"summary")
        .expect("private checkpoint write");

    let mut directory = artifact_root.path().to_path_buf();
    let project_component = project.to_string();
    let seat_component = seat.to_string();
    for component in [
        "seats",
        project_component.as_str(),
        seat_component.as_str(),
        "continuity",
    ] {
        directory.push(component);
        let metadata = fs::metadata(&directory).expect("checkpoint directory metadata");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    }
    assert_eq!(
        fs::read(directory.join("checkpoint.json")).unwrap(),
        b"summary"
    );
}

#[test]
fn checkpoint_loader_ignores_an_unadmitted_orphan_artifact() {
    let directory = tempfile::tempdir().expect("temporary artifact directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let history = vec![text_message("durable source")];
    let candidate = checkpoint_candidate(project, seat, Generation::FIRST, &history, "summary");
    let relative = checkpoint_relative_path(&candidate.checkpoint, &candidate.content_hash)
        .expect("valid internal relative path");
    let bytes = serde_json::to_vec(&candidate.checkpoint).expect("checkpoint serialization");
    crate::write_private_artifact_beneath(directory.path(), &relative, &bytes)
        .expect("orphan artifact write");

    let loaded = read_admitted_summary_candidates(directory.path(), &[])
        .expect("orphan artifacts are not recovery candidates");

    assert_eq!(loaded, Vec::<CheckpointCandidate>::new());
}

#[cfg(unix)]
#[test]
fn checkpoint_loader_rejects_an_admitted_artifact_symlink_outside_root() {
    use std::os::unix::fs::symlink;

    let artifact_root = tempfile::tempdir().expect("artifact root");
    let outside = tempfile::tempdir().expect("outside directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let history = vec![text_message("durable source")];
    let candidate = checkpoint_candidate(project, seat, Generation::FIRST, &history, "summary");
    let relative = checkpoint_relative_path(&candidate.checkpoint, &candidate.content_hash)
        .expect("valid internal relative path");
    let path = artifact_root.path().join(relative.as_str());
    let bytes = serde_json::to_vec(&candidate.checkpoint).expect("checkpoint serialization");
    crate::write_private_artifact_beneath(artifact_root.path(), &relative, &bytes)
        .expect("internal checkpoint write");
    let external_file = outside.path().join("checkpoint.json");
    fs::rename(&path, &external_file).expect("move private checkpoint outside root");
    symlink(&external_file, &path).expect("outside checkpoint symlink");

    assert!(
        read_admitted_summary_candidates(
            artifact_root.path(),
            &[checkpoint_admission(&candidate, 1)]
        )
        .is_err()
    );
}

fn checkpoint_candidate(
    project: ProjectId,
    seat: SeatId,
    generation: Generation,
    source_prefix: &[Message],
    summary: &str,
) -> CheckpointCandidate {
    let checkpoint = SummaryCheckpoint::new(NewCheckpointInput {
        project,
        seat,
        source_run: RunId::new(),
        source_attempt: AttemptId::new(),
        source_high_water: Some(1),
        source_transcript_fingerprint: ContentHash::sha256(b"source snapshot"),
        owner_generation: generation,
        source_prefix,
        parent_checkpoint_hash: None,
        model: "gpt-6-luna".to_owned(),
        summary: text_message(summary),
        summary_usage: None,
    })
    .expect("checkpoint encodes");
    let content_hash = checkpoint.content_hash().expect("checkpoint hashes");
    CheckpointCandidate {
        checkpoint,
        content_hash,
    }
}

fn checkpoint_admission(
    candidate: &CheckpointCandidate,
    revision: u64,
) -> ContextCheckpointAdmission {
    ContextCheckpointAdmission {
        project: candidate.checkpoint.project,
        seat: candidate.checkpoint.seat,
        revision,
        checkpoint_hash: candidate.content_hash.clone(),
        parent_hash: candidate.checkpoint.parent_checkpoint_hash.clone(),
        authority_run: candidate.checkpoint.source_run,
        authority_attempt: candidate.checkpoint.source_attempt,
        source_run: candidate.checkpoint.source_run,
        source_attempt: candidate.checkpoint.source_attempt,
        source_high_water: candidate.checkpoint.source_high_water,
        source_transcript_fingerprint: candidate.checkpoint.source_transcript_fingerprint.clone(),
        covered_message_count: candidate.checkpoint.covered_message_count as u64,
        covered_through: candidate.checkpoint.covered_through,
        source_prefix_hash: candidate.checkpoint.source_prefix_hash.clone(),
        owner_generation: candidate.checkpoint.owner_generation,
        format_version: candidate.checkpoint.format_version,
        summary_version: candidate.checkpoint.summary_version,
    }
}
