//! Opt-in live `OpenAI` or `Anthropic` sign-in and Runtime tool-call proof.
//! Requires macOS and Tayo's browser consent. The authorization URL and credentials are never printed.
//! Successful sign-in persists credentials in Hull's Keychain; this example does not sign them out.
//! Run `cargo run --locked -p hull-runtime --example live_proof -- --provider openai`
//! or `cargo run --locked -p hull-runtime --example live_proof -- --provider anthropic`.
//! Add `--model <model-id>` to use a different model. The `OpenAI` default follows the SIWC
//! models-and-inference example, which recommends selecting from the signed-in account's catalog
//! (checked 2026-10-22): <https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference>.

use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderId, Route, RouteCapabilities, RouteId,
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

const OPENAI_MODEL: &str = "gpt-6.1-sol";
const ANTHROPIC_MODEL: &str = "claude-sonnet-5-5";

#[derive(Clone, Copy)]
struct Failure {
    stage: &'static str,
    reason: FailureReason,
}

#[derive(Clone, Copy)]
enum FailureReason {
    InvalidArguments,
    SetupFailed,
    OAuthFailed,
    BrowserOpenFailed,
    Authentication,
    RateLimited,
    Transient,
    InvalidRequest,
    UnsupportedCapability,
    Cancelled,
    Protocol,
    ProviderUnknown,
    RuntimeFailed,
    KeychainDenied,
    ToolFormat,
    HttpResponse {
        status: u16,
        error_type: &'static str,
    },
}

impl FailureReason {
    fn as_string(self) -> String {
        match self {
            Self::InvalidArguments => "invalid_arguments".to_owned(),
            Self::SetupFailed => "setup_failed".to_owned(),
            Self::OAuthFailed => "oauth_failed".to_owned(),
            Self::BrowserOpenFailed => "browser_open_failed".to_owned(),
            Self::Authentication => "authentication".to_owned(),
            Self::RateLimited => "rate_limited".to_owned(),
            Self::Transient => "transient".to_owned(),
            Self::InvalidRequest => "invalid_request".to_owned(),
            Self::UnsupportedCapability => "unsupported_capability".to_owned(),
            Self::Cancelled => "cancelled".to_owned(),
            Self::Protocol => "protocol".to_owned(),
            Self::ProviderUnknown => "provider_unknown".to_owned(),
            Self::RuntimeFailed => "runtime_failed".to_owned(),
            Self::KeychainDenied => "keychain_denied".to_owned(),
            Self::ToolFormat => "tool_format".to_owned(),
            Self::HttpResponse { status, error_type } => {
                format!("http_{status}_{error_type}")
            }
        }
    }
}

fn provider_failure_reason(error: &ProviderError) -> FailureReason {
    match error {
        ProviderError::Authentication => FailureReason::Authentication,
        ProviderError::RateLimited { .. } => FailureReason::RateLimited,
        ProviderError::Transient => FailureReason::Transient,
        ProviderError::InvalidRequest => FailureReason::InvalidRequest,
        ProviderError::UnsupportedCapability => FailureReason::UnsupportedCapability,
        ProviderError::Cancelled => FailureReason::Cancelled,
        ProviderError::Protocol => FailureReason::Protocol,
        ProviderError::HttpResponse {
            status, error_type, ..
        } => FailureReason::HttpResponse {
            status: *status,
            error_type: safe_http_error_type(error_type),
        },
        _ => FailureReason::ProviderUnknown,
    }
}

fn safe_http_error_type(error_type: &str) -> &'static str {
    match error_type {
        "invalid_request_error" => "invalid_request_error",
        "authentication_error" => "authentication_error",
        "billing_error" => "billing_error",
        "permission_error" => "permission_error",
        "not_found_error" => "not_found_error",
        "conflict_error" => "conflict_error",
        "request_too_large" => "request_too_large",
        "rate_limit_error" => "rate_limit_error",
        "api_error" => "api_error",
        "timeout_error" => "timeout_error",
        "overloaded_error" => "overloaded_error",
        _ => "unknown",
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let Some((provider, model)) = parse_arguments() else {
        println!(
            "provider=unknown model=unknown status=failed stage=arguments reason=invalid_arguments tool_result_ok=false"
        );
        return ExitCode::FAILURE;
    };
    match run(provider, &model).await {
        Ok(()) => {
            println!(
                "provider={provider} model={model} status=success stage=complete tool_result_ok=true"
            );
            ExitCode::SUCCESS
        }
        Err(failure) => {
            println!(
                "provider={provider} model={model} status=failed stage={} reason={} tool_result_ok=false",
                failure.stage,
                failure.reason.as_string()
            );
            ExitCode::FAILURE
        }
    }
}

fn parse_arguments() -> Option<(&'static str, String)> {
    let mut args = std::env::args().skip(1);
    let mut provider = None;
    let mut model = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--provider" if provider.is_none() => {
                provider = match args.next()?.as_str() {
                    "openai" => Some("openai"),
                    "anthropic" => Some("anthropic"),
                    _ => return None,
                };
            }
            "--model" if model.is_none() => {
                let requested = args.next()?;
                if !valid_model_id(&requested) {
                    return None;
                }
                model = Some(requested);
            }
            _ => return None,
        }
    }
    let provider = provider?;
    Some((
        provider,
        model.unwrap_or_else(|| model_for(provider).to_owned()),
    ))
}

fn valid_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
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
) -> Result<(ProviderId, CredentialRef, Arc<dyn Provider>), Failure> {
    let provider_id = ProviderId::from(provider);
    match provider {
        "openai" => {
            let sessions = Arc::new(OpenAiSiwcSessionManager::new().map_err(|_| Failure {
                stage: "sign_in",
                reason: FailureReason::KeychainDenied,
            })?);
            let attempt = sessions.begin_sign_in(None).await.map_err(|_| Failure {
                stage: "sign_in",
                reason: FailureReason::OAuthFailed,
            })?;
            println!("provider={provider} status=waiting_for_Tayo_browser_consent");
            open_browser(attempt.authorization_url().as_str()).map_err(|()| Failure {
                stage: "sign_in",
                reason: FailureReason::BrowserOpenFailed,
            })?;
            let credential = sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|_| Failure {
                    stage: "sign_in",
                    reason: FailureReason::OAuthFailed,
                })?;
            let adapter: Arc<dyn Provider> =
                Arc::new(OpenAiAdapter::with_siwc(provider_id.clone(), sessions));
            Ok((provider_id, credential, adapter))
        }
        "anthropic" => {
            let sessions = Arc::new(AnthropicOAuthSessionManager::new().map_err(|_| Failure {
                stage: "sign_in",
                reason: FailureReason::KeychainDenied,
            })?);
            let credential = CredentialRef::from("live-auth-proof-anthropic");
            let attempt = sessions
                .begin_sign_in(credential.clone())
                .await
                .map_err(|_| Failure {
                    stage: "sign_in",
                    reason: FailureReason::OAuthFailed,
                })?;
            println!("provider={provider} status=waiting_for_Tayo_browser_consent");
            open_browser(attempt.authorization_url().as_str()).map_err(|()| Failure {
                stage: "sign_in",
                reason: FailureReason::BrowserOpenFailed,
            })?;
            sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|_| Failure {
                    stage: "sign_in",
                    reason: FailureReason::OAuthFailed,
                })?;
            let adapter: Arc<dyn Provider> = Arc::new(AnthropicAdapter::with_subscription_oauth(
                provider_id.clone(),
                sessions,
            ));
            Ok((provider_id, credential, adapter))
        }
        _ => Err(Failure {
            stage: "sign_in",
            reason: FailureReason::OAuthFailed,
        }),
    }
}

#[allow(clippy::too_many_lines)]
async fn run(provider: &'static str, model: &str) -> Result<(), Failure> {
    let (provider_id, credential, adapter) = sign_in(provider).await?;
    let setup_failure = || Failure {
        stage: "setup",
        reason: FailureReason::SetupFailed,
    };
    let root = tempfile::tempdir().map_err(|_| setup_failure())?;
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).map_err(|_| setup_failure())?;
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
        model,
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
        Store::open(root.path().join("store.sqlite")).map_err(|_| setup_failure())?,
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
    .map_err(|_| setup_failure())?;

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "live-auth-proof".to_owned(),
        })
        .await
        .map_err(|_| setup_failure())?;
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "live-proof-seat".to_owned(),
            role: "assistant".to_owned(),
        })
        .await
        .map_err(|_| setup_failure())?;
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
        .map_err(|_| setup_failure())?;

    let generated = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).map_err(|_| setup_failure())?,
            owner,
            route: route_id,
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/live-auth-proof.toml").map_err(|_| setup_failure())?,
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
        .map_err(|_| Failure {
            stage: "shutdown",
            reason: FailureReason::RuntimeFailed,
        })?;
    if tool_result_ok {
        Ok(())
    } else if generated.is_ok() {
        Err(Failure {
            stage: "tool_result",
            reason: FailureReason::ToolFormat,
        })
    } else if let Err(hull_runtime::RuntimeError::Provider(error)) = &generated {
        Err(Failure {
            stage: "generate",
            reason: provider_failure_reason(error),
        })
    } else {
        Err(Failure {
            stage: "generate",
            reason: FailureReason::RuntimeFailed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FailureReason, ProviderError, provider_failure_reason, safe_http_error_type, valid_model_id,
    };

    #[test]
    fn model_override_accepts_ids_and_rejects_output_injection() {
        assert!(valid_model_id("gpt-6.1-sol"));
        assert!(valid_model_id("claude-sonnet-5-5"));
        assert!(valid_model_id("custom_model.v2"));
        assert!(!valid_model_id(""));
        assert!(!valid_model_id("two words"));
        assert!(!valid_model_id("model\nstatus=success"));
        assert!(!valid_model_id(&"m".repeat(129)));
    }

    #[test]
    fn every_provider_failure_has_a_specific_redacted_reason() {
        let cases = [
            (ProviderError::Authentication, "authentication"),
            (
                ProviderError::RateLimited { retry_after: None },
                "rate_limited",
            ),
            (ProviderError::Transient, "transient"),
            (ProviderError::InvalidRequest, "invalid_request"),
            (
                ProviderError::UnsupportedCapability,
                "unsupported_capability",
            ),
            (ProviderError::Cancelled, "cancelled"),
            (ProviderError::Protocol, "protocol"),
        ];
        for (error, expected) in cases {
            assert_eq!(provider_failure_reason(&error).as_string(), expected);
        }
        let http_error = ProviderError::HttpResponse {
            status: 402,
            error_type: "billing_error",
            source: Box::new(ProviderError::Protocol),
        };
        assert_eq!(
            provider_failure_reason(&http_error).as_string(),
            "http_402_billing_error"
        );
        assert_eq!(safe_http_error_type("private body text"), "unknown");
        assert_eq!(
            FailureReason::HttpResponse {
                status: 400,
                error_type: safe_http_error_type("private body text"),
            }
            .as_string(),
            "http_400_unknown"
        );
    }
}
