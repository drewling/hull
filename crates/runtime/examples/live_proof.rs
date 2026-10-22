//! Opt-in live `OpenAI` sign-in and Runtime tool-call proof.
//! Requires macOS and the user's browser consent. The authorization URL and credentials are never printed.
//! Run with: `cargo run --locked -p hull-runtime --example live_proof -- --provider openai`

use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, ProviderId, Route, RouteCapabilities, RouteId,
    adapters::{OpenAiAdapter, OpenAiSiwcSessionManager},
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration};
use hull_store::Store;
use std::{
    fs,
    process::{Command, ExitCode, Stdio},
    sync::Arc,
};

const PROVIDER: &str = "openai";
const MODEL: &str = "gpt-6-astra";

#[tokio::main]
async fn main() -> ExitCode {
    if let Ok(tool_result_ok) = run().await {
        println!(
            "provider={PROVIDER} model={MODEL} status={} tool_result_ok={tool_result_ok}",
            if tool_result_ok { "success" } else { "failed" }
        );
        if tool_result_ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    } else {
        println!("provider={PROVIDER} model={MODEL} status=failed tool_result_ok=false");
        ExitCode::FAILURE
    }
}

#[allow(clippy::too_many_lines)]
async fn run() -> Result<bool, ()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--provider")
        || args.next().as_deref() != Some(PROVIDER)
        || args.next().is_some()
    {
        return Err(());
    }

    let sessions = Arc::new(OpenAiSiwcSessionManager::new().map_err(|_| ())?);
    let attempt = sessions.begin_sign_in(None).await.map_err(|_| ())?;
    println!("provider={PROVIDER} status=waiting_for_browser_consent");
    let opened = Command::new("open")
        .arg(attempt.authorization_url().as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| ())?;
    if !opened.success() {
        return Err(());
    }
    let credential = sessions.complete_sign_in(attempt).await.map_err(|_| ())?;

    let root = tempfile::tempdir().map_err(|_| ())?;
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).map_err(|_| ())?;
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let route_id = RouteId::from("live-auth-proof-route");
    let provider_id = ProviderId::from(PROVIDER);
    let adapter = Arc::new(OpenAiAdapter::with_siwc(provider_id.clone(), sessions));
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://api.openai.com/v1",
        MODEL,
        Some(credential),
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
        DisclosureApprovals::from_iter([DisclosureCategory::Project]),
    );
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).map_err(|_| ())?,
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: PROVIDER.to_owned(),
            adapter,
        }],
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .map_err(|_| ())?;

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "live-auth-proof".to_owned(),
        })
        .await
        .map_err(|_| ())?;
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "live-proof-seat".to_owned(),
            role: "assistant".to_owned(),
        })
        .await
        .map_err(|_| ())?;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "write one live proof file".to_owned(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .map_err(|_| ())?;

    let generated = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).map_err(|_| ())?,
            owner,
            route: route_id,
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/live-auth-proof.toml").map_err(|_| ())?,
                ContentHash::sha256(b"live-auth-proof"),
            ),
            messages: vec![
                Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: "Use the requested project.write_file tool exactly once.".into(),
                    }],
                ),
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Call project.write_file once to create proof.txt with the exact content `Hull live sign-in tool call succeeded`. Then finish.".into(),
                    }],
                ),
            ],
            max_output_tokens: Some(128),
        })
        .await;
    let tool_result_ok = generated.is_ok()
        && fs::read_to_string(project_root.join("proof.txt"))
            .is_ok_and(|text| text == "Hull live sign-in tool call succeeded");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .map_err(|_| ())?;
    Ok(tool_result_ok)
}
