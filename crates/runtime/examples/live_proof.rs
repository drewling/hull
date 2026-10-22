use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, DisclosureApprovals,
    DisclosureCategory, ProviderId, Route, RouteCapabilities, RouteId,
    adapters::{AnthropicAdapter, OpenAiAdapter},
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration};
use hull_store::Store;
use std::{fs, sync::Arc, time::Instant};

#[tokio::main]
#[allow(clippy::too_many_lines)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let provider = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "anthropic".into());
    let (provider_id, adapter, model, input_rate, output_rate): (
        ProviderId,
        Arc<dyn hull_providers::Provider>,
        &'static str,
        u64,
        u64,
    ) = match provider.as_str() {
        "anthropic" => {
            let id = ProviderId::from("anthropic");
            (
                id.clone(),
                Arc::new(AnthropicAdapter::from_jcode_oauth(
                    id,
                    "https://api.anthropic.com",
                )),
                "claude-sonnet-4-5",
                3_000_000,
                15_000_000,
            )
        }
        "openai" => {
            let id = ProviderId::from("openai");
            (
                id.clone(),
                Arc::new(OpenAiAdapter::from_jcode_oauth(id)),
                "gpt-6-astra",
                10_000_000,
                50_000_000,
            )
        }
        _ => return Err("provider must be anthropic or openai".into()),
    };
    let root = tempfile::tempdir()?;
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root)?;
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let route_id = RouteId::from("live-proof-route");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        match provider.as_str() {
            "anthropic" => "https://api.anthropic.com",
            "openai" => "https://chatgpt.com/backend-api/codex",
            _ => unreachable!(),
        },
        model,
        Some(CredentialRef::from("live-proof-credential")),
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
    let artifacts = root.path().join("artifacts");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite"))?,
        &artifacts,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id.clone(),
            name: provider.clone(),
            adapter,
        }],
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )?;
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "live-proof".into(),
        })
        .await?;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "write one proof file".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await?;
    let command_id = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let start = Instant::now();
    let result = runtime.submit(RuntimeCommand::Generate {
        command_id, run, attempt, task, scope: Scope::new(project, None, None)?, owner,
        route: route_id,
        route_source: SourceRevision::new(ProjectRelativePath::new("routes/live-proof.toml")?, ContentHash::sha256(b"live-proof")),
        messages: vec![
            Message::new(MessageId::new(), Role::System, vec![ContentBlock::Text {
                text: "You are a coding assistant. Use the requested tool exactly once.".into(),
            }]),
            Message::new(MessageId::new(), Role::User, vec![ContentBlock::Text {
                text: "Use project.write_file exactly once to create proof.txt with the content `runtime tool call ok`. Then confirm briefly.".into(),
            }]),
        ],
        max_output_tokens: None,
    }).await;
    let latency_ms = start.elapsed().as_millis();
    let output = project_root.join("proof.txt");
    let tool_ok = fs::read_to_string(output).is_ok_and(|s| s == "runtime tool call ok");
    let mut input = 0_u64;
    let mut output_tokens = 0_u64;
    if result.is_ok()
        && let Ok(events) = runtime
            .events_after(project, hull_core::EventCursor::ZERO)
            .await
    {
        for envelope in events.events {
            if let hull_core::DomainEvent::UsageRecorded { usage, .. } = envelope.event
                && usage.run == run
                && let Some(tokens) = usage.tokens
            {
                input = tokens.input;
                output_tokens = tokens.output;
            }
        }
    }
    let cost_micros = (u128::from(input) * u128::from(input_rate)
        + u128::from(output_tokens) * u128::from(output_rate))
        / 1_000_000;
    match result {
        Ok(_) => println!(
            "provider={provider} model={model} latency_ms={latency_ms} input_tokens={input} output_tokens={output_tokens} tool_result_ok={tool_ok} estimated_cost_usd={}.{:06}",
            cost_micros / 1_000_000,
            cost_micros % 1_000_000
        ),
        Err(error) => {
            println!(
                "provider={provider} model={model} latency_ms={latency_ms} error={error:?} message={error}"
            );
        }
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}
