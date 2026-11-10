use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures_util::stream;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, CommandId, ContentBlock, ContentHash,
    DecisionResponsePayload, DecisionValue, Message, MessageId, ProjectId, ProjectRelativePath,
    ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
    WakeId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, WakeDispatchInput,
    WakeDispatchOutcome, WorkExecutionInputV1,
    cli::{self, CliCommand, parse_args},
};
use hull_store::{AnswerDecisionInput, CreateWorkInput, DecisionInboxFilter, Store};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[test]
fn work_create_reports_when_the_app_holds_the_project_store() {
    let directory = TempDir::new().unwrap();
    let _app_store = Store::open(directory.path().join("hull.sqlite")).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["work", "create", "A task that must not start"])
        .env("HULL_DATA_DIR", directory.path())
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert_eq!(output.stdout.as_slice(), b"");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("work not started: the app holds this project; start it from the app"),
        "unexpected CLI error: {stderr}"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn work_commands_report_queued_creation_and_status_from_binary() {
    let directory = TempDir::new().unwrap();
    let (runtime, project) = cli::open_runtime(directory.path()).await.unwrap();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "CLI acceptance seat".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let project_text = project.to_string();
    let seat_text = seat.to_string();

    let (created_stdout, created_json) = run_json_command(
        directory.path(),
        &[
            "work",
            "create",
            "--project",
            project_text.as_str(),
            "--seat",
            seat_text.as_str(),
            "A CLI acceptance task",
            "--json",
        ],
    );
    assert_eq!(created_json["status"], "queued");
    assert_eq!(created_json["run"], serde_json::Value::Null);
    assert_eq!(created_json["run_status"], "not_started");
    assert!(
        created_json["start_reason"]
            .as_str()
            .unwrap()
            .contains("no configured provider route")
    );
    assert_eq!(created_json["seat"], seat.to_string());
    eprintln!("hull work create output: {}", created_stdout.trim());

    let task = created_json["task"].as_str().unwrap();
    let (list_stdout, list_json) = run_json_command(
        directory.path(),
        &["work", "list", "--project", project_text.as_str(), "--json"],
    );
    assert!(
        list_json["works"]
            .as_array()
            .unwrap()
            .iter()
            .any(|work| { work["task"] == task && work["status"] == "queued" })
    );
    eprintln!("hull work list output: {}", list_stdout.trim());

    let (status_stdout, status_json) = run_json_command(
        directory.path(),
        &[
            "work",
            "status",
            task,
            "--project",
            project_text.as_str(),
            "--json",
        ],
    );
    assert_eq!(status_json["task"], task);
    assert_eq!(status_json["status"], "queued");
    assert_eq!(status_json["run"], serde_json::Value::Null);
    assert_eq!(status_json["run_status"], serde_json::Value::Null);
    eprintln!("hull work status output: {}", status_stdout.trim());
}

fn run_json_command(data_dir: &Path, args: &[&str]) -> (String, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(args)
        .env("HULL_DATA_DIR", data_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "hull {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json = serde_json::from_str(&stdout).unwrap();
    (stdout, json)
}

struct AskUserProvider(Arc<AtomicUsize>);

impl Provider for AskUserProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call = self.0.fetch_add(1, Ordering::SeqCst);
        let has_ask_user = request
            .tools()
            .iter()
            .any(|schema| schema.name == "project.ask_user");
        Box::pin(async move {
            assert!(
                has_ask_user,
                "Runtime must expose its built-in Ask User tool"
            );
            if call == 0 {
                let provider_call_id = ProviderCallId::new("ask-user-generate-call").unwrap();
                let arguments = serde_json::json!({
                    "question": "Should the task continue?",
                    "options": ["Continue", "Stop"]
                });
                let fragment = serde_json::to_string(&arguments).unwrap();
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.ask_user".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.ask_user".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta(
                        "Continued after the user answered.".into(),
                    )),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

fn artifact(project: ProjectId, relative: &str, bytes: &[u8]) -> ArtifactRef {
    ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/{relative}")).unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some("text/plain".into()),
    }
}

fn persist_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) -> PathBuf {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

#[path = "work_routing_acceptance/ask_user.rs"]
mod ask_user;
