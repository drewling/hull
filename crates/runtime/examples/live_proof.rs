//! Opt-in live `OpenAI` or `Anthropic` sign-in and Runtime tool-call proof.
//! Requires macOS and Tayo's browser consent. The authorization URL and credentials are never printed.
//! Run `cargo run --locked -p hull-runtime --example live_proof -- --provider openai`
//! or `cargo run --locked -p hull-runtime --example live_proof -- --provider anthropic`.

use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderId, Route, RouteCapabilities, RouteId,
    adapters::{
        AnthropicAdapter, AnthropicOAuthSessionManager, OpenAiAdapter, OpenAiSiwcSessionManager,
    },
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration};
use hull_store::Store;
use std::{
    fs,
    process::{Command, ExitCode, Stdio},
    sync::Arc,
};

const OPENAI_MODEL: &str = "gpt-6-astra";
const ANTHROPIC_MODEL: &str = "claude-sonnet-4-5";

#[tokio::main]
async fn main() -> ExitCode {
    let Some(provider) = parse_provider() else {
        println!("provider=unknown status=failed tool_result_ok=false");
        return ExitCode::FAILURE;
    };
    if let Ok(tool_result_ok) = run(provider).await {
        let model = model_for(provider);
        println!(
            "provider={provider} model={model} status={} tool_result_ok={tool_result_ok}",
            if tool_result_ok { "success" } else { "failed" }
        );
        if tool_result_ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    } else {
        println!(
            "provider={provider} model={} status=failed tool_result_ok=false",
            model_for(provider)
        );
        ExitCode::FAILURE
    }
}

fn parse_provider() -> Option<&'static str> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--provider") {
        return None;
    }
    let provider = args.next()?;
    if args.next().is_some() {
        return None;
    }
    match provider.as_str() {
        "openai" => Some("openai"),
        "anthropic" => Some("anthropic"),
        _ => None,
    }
}

fn model_for(provider: &str) -> &'static str {
    match provider {
        "openai" => OPENAI_MODEL,
        _ => ANTHROPIC_MODEL,
    }
}

fn open_browser(url: &str) -> Result<(), ()> {
    let opened = Command::new("open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| ())?;
    opened.success().then_some(()).ok_or(())
}

async fn sign_in(
    provider: &'static str,
) -> Result<(ProviderId, CredentialRef, Arc<dyn Provider>), ()> {
    let provider_id = ProviderId::from(provider);
    match provider {
        "openai" => {
            let sessions = Arc::new(OpenAiSiwcSessionManager::new().map_err(|_| ())?);
            let attempt = sessions.begin_sign_in(None).await.map_err(|_| ())?;
            println!("provider={provider} status=waiting_for_Tayo_browser_consent");
            open_browser(attempt.authorization_url().as_str())?;
            let credential = sessions.complete_sign_in(attempt).await.map_err(|_| ())?;
            let adapter: Arc<dyn Provider> =
                Arc::new(OpenAiAdapter::with_siwc(provider_id.clone(), sessions));
            Ok((provider_id, credential, adapter))
        }
        "anthropic" => {
            let sessions = Arc::new(AnthropicOAuthSessionManager::new().map_err(|_| ())?);
            let credential = CredentialRef::from("live-auth-proof-anthropic");
            let attempt = sessions
                .begin_sign_in(credential.clone())
                .await
                .map_err(|_| ())?;
            println!("provider={provider} status=waiting_for_Tayo_browser_consent");
            open_browser(attempt.authorization_url().as_str())?;
            sessions.complete_sign_in(attempt).await.map_err(|_| ())?;
            let adapter: Arc<dyn Provider> = Arc::new(AnthropicAdapter::with_subscription_oauth(
                provider_id.clone(),
                sessions,
            ));
            Ok((provider_id, credential, adapter))
        }
        _ => Err(()),
    }
}

#[allow(clippy::too_many_lines)]
async fn run(provider: &'static str) -> Result<bool, ()> {
    let (provider_id, credential, adapter) = sign_in(provider).await?;
    let root = tempfile::tempdir().map_err(|_| ())?;
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).map_err(|_| ())?;
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let route_id = RouteId::from("live-auth-proof-route");
    let base_url = if provider == "openai" {
        "https://api.openai.com/v1"
    } else {
        "https://api.anthropic.com"
    };
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        base_url,
        model_for(provider),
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
            name: provider.to_owned(),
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
