//! Opt-in live `OpenAI` or `Anthropic` sign-in and Runtime tool-call proof.
//! Requires macOS and either a valid Hull SIWC session or Tayo's browser consent. The authorization
//! URL and credentials are never printed.
//! Successful sign-in persists credentials in Hull's Keychain; this example does not sign them out.
//! Run `cargo run --locked -p hull-runtime --example live_proof -- --provider openai`
//! or `cargo run --locked -p hull-runtime --example live_proof -- --provider anthropic`.
//! Add `--model <model-id>` to use a different model. The `OpenAI` default follows the SIWC
//! models-and-inference example, which recommends selecting from the signed-in account's catalog
//! (checked 2026-10-22): <https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference>.
//! Add `--evidence-dir <empty-directory>` to retain the `SQLite` database and project artifacts.
//! `OpenAI` can reuse a saved Hull SIWC registration only when its known reference is supplied by
//! `HULL_OPENAI_SIWC_CREDENTIAL_REF`; the selector and credentials are never printed. Sign-in
//! currently mints a per-session reference, so discovering and reusing that generated reference is
//! future work. Add
//! `--fallback-proof` with `--provider openai --model gpt-6.1-sol` to inject a transient first-route
//! failure before the real `OpenAI` adapter completes the second route. This mode requires
//! `--evidence-dir`.

use futures_util::stream;
use hull_core::{
    AttemptId, AttemptState, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId,
    ProjectId, ProjectRelativePath, QueueItemId, Role, RunId, RunState, Scope, SeatId,
    SourceRevision, TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
    adapters::{
        AnthropicAdapter, AnthropicOAuthError, AnthropicOAuthSessionManager, OpenAiAdapter,
        OpenAiSiwcError, OpenAiSiwcSessionManager,
    },
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration};
use hull_store::Store;
use std::{
    fs,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const OPENAI_MODEL: &str = "gpt-6.1-sol";
const ANTHROPIC_MODEL: &str = "claude-sonnet-5-5";
const OPENAI_CREDENTIAL_REF_ENV: &str = "HULL_OPENAI_SIWC_CREDENTIAL_REF";
const DATABASE_FILE: &str = "store.sqlite";
const PROOF_CONTENT: &str = "Hull live sign-in tool call succeeded";

struct Options {
    provider: &'static str,
    model: String,
    evidence_dir: Option<PathBuf>,
    fallback_proof: bool,
}

struct ProofSummary {
    run: RunId,
    tool_result_ok: bool,
    attempt_count: usize,
    injected_attempt: Option<AttemptId>,
    attempts: Vec<(AttemptId, AttemptState, String)>,
    usages: Vec<hull_core::UsageRecord>,
    tool_calls: Vec<(hull_core::ToolCallId, &'static str)>,
}

struct EvidenceRoot {
    path: PathBuf,
    _temporary: Option<tempfile::TempDir>,
}

struct InjectedTransientThenLive {
    live: Arc<dyn Provider>,
    calls: AtomicUsize,
}

impl Provider for InjectedTransientThenLive {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability {
        self.live.capabilities(route)
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            Box::pin(async {
                let events: Vec<Result<ProviderEvent, ProviderError>> =
                    vec![Err(ProviderError::Transient)];
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            })
        } else {
            self.live.stream(request, cancellation)
        }
    }
}

struct Failure {
    stage: &'static str,
    reason: FailureReason,
}

#[derive(Clone)]
enum FailureReason {
    SetupFailed,
    OAuthFailed,
    BrowserOpenFailed,
    Authentication,
    RateLimited,
    Transient,
    InvalidRequest,
    UnsupportedCapability,
    Cancelled,
    MaxTokens,
    Protocol,
    ProtocolDiagnostic(Box<ProtocolDiagnosticDetails>),
    ProviderUnknown,
    RuntimeFailed,
    KeychainDenied,
    ToolFormat,
    HttpResponse {
        status: u16,
        error_type: &'static str,
    },
}

#[derive(Clone)]
struct ProtocolDiagnosticDetails {
    http_status: Option<u16>,
    error_type: Option<&'static str>,
    event_type: &'static str,
    block_type: Option<&'static str>,
    delta_type: Option<&'static str>,
    event_types: Box<[&'static str]>,
    open_tool_blocks: usize,
    stop_reason: Option<&'static str>,
    stop_seen: bool,
}

impl FailureReason {
    fn render(self) -> String {
        match self {
            Self::SetupFailed => "setup_failed".to_owned(),
            Self::OAuthFailed => "oauth_failed".to_owned(),
            Self::BrowserOpenFailed => "browser_open_failed".to_owned(),
            Self::Authentication => "authentication".to_owned(),
            Self::RateLimited => "rate_limited".to_owned(),
            Self::Transient => "transient".to_owned(),
            Self::InvalidRequest => "invalid_request".to_owned(),
            Self::UnsupportedCapability => "unsupported_capability".to_owned(),
            Self::Cancelled => "cancelled".to_owned(),
            Self::MaxTokens => "max_tokens".to_owned(),
            Self::Protocol => "protocol".to_owned(),
            Self::ProtocolDiagnostic(details) => {
                let ProtocolDiagnosticDetails {
                    http_status,
                    error_type,
                    event_type,
                    block_type,
                    delta_type,
                    event_types,
                    open_tool_blocks,
                    stop_reason,
                    stop_seen,
                } = *details;
                let event_types = event_types
                    .iter()
                    .take(12)
                    .map(|event| safe_protocol_event_type(event))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "protocol http_status={} error_type={} event_type={} block_type={} delta_type={} event_types={} open_tool_blocks={} stop_reason={} stop_seen={}",
                    http_status.map_or_else(|| "none".to_owned(), |status| status.to_string()),
                    error_type.map_or("none", safe_http_error_type),
                    safe_protocol_event_type(event_type),
                    block_type.map_or("none", safe_protocol_block_type),
                    delta_type.map_or("none", safe_protocol_delta_type),
                    if event_types.is_empty() {
                        "none"
                    } else {
                        &event_types
                    },
                    open_tool_blocks,
                    stop_reason.map_or("none", safe_protocol_stop_reason),
                    stop_seen,
                )
            }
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
        ProviderError::MaxTokens => FailureReason::MaxTokens,
        ProviderError::Protocol => FailureReason::Protocol,
        ProviderError::ProtocolDiagnostic { diagnostic, .. } => {
            FailureReason::ProtocolDiagnostic(Box::new(ProtocolDiagnosticDetails {
                http_status: diagnostic.http_status,
                error_type: diagnostic.error_type,
                event_type: diagnostic.event_type,
                block_type: diagnostic.block_type,
                delta_type: diagnostic.delta_type,
                event_types: diagnostic.event_types.to_vec().into_boxed_slice(),
                open_tool_blocks: diagnostic.open_tool_blocks,
                stop_reason: diagnostic.stop_reason,
                stop_seen: diagnostic.stop_seen,
            }))
        }
        ProviderError::HttpResponse {
            status, error_type, ..
        } => FailureReason::HttpResponse {
            status: *status,
            error_type: safe_http_error_type(error_type),
        },
        _ => FailureReason::ProviderUnknown,
    }
}

fn anthropic_oauth_failure_reason(error: &AnthropicOAuthError) -> FailureReason {
    if error.is_keychain_denied() {
        FailureReason::KeychainDenied
    } else {
        FailureReason::OAuthFailed
    }
}

fn openai_siwc_failure_reason(error: &OpenAiSiwcError) -> FailureReason {
    if error.is_keychain_denied() {
        FailureReason::KeychainDenied
    } else {
        FailureReason::OAuthFailed
    }
}

fn safe_protocol_stop_reason(value: &str) -> &'static str {
    match value {
        "end_turn" => "end_turn",
        "max_tokens" => "max_tokens",
        "stop_sequence" => "stop_sequence",
        "tool_use" => "tool_use",
        "pause_turn" => "pause_turn",
        "refusal" => "refusal",
        "model_context_window_exceeded" => "model_context_window_exceeded",
        _ => "other",
    }
}

fn safe_protocol_event_type(value: &str) -> &'static str {
    match value {
        "message_start" => "message_start",
        "content_block_start" => "content_block_start",
        "content_block_delta" => "content_block_delta",
        "content_block_stop" => "content_block_stop",
        "message_delta" => "message_delta",
        "message_stop" => "message_stop",
        "error" => "error",
        "ping" => "ping",
        _ => "other",
    }
}

fn safe_protocol_block_type(value: &str) -> &'static str {
    match value {
        "text" => "text",
        "tool_use" => "tool_use",
        "server_tool_use" => "server_tool_use",
        "thinking" => "thinking",
        "redacted_thinking" => "redacted_thinking",
        "web_search_tool_result" => "web_search_tool_result",
        "bash_code_execution_tool_result" => "bash_code_execution_tool_result",
        "text_editor_code_execution_tool_result" => "text_editor_code_execution_tool_result",
        _ => "other",
    }
}

fn safe_protocol_delta_type(value: &str) -> &'static str {
    match value {
        "text_delta" => "text_delta",
        "input_json_delta" => "input_json_delta",
        "thinking_delta" => "thinking_delta",
        "signature_delta" => "signature_delta",
        "citations_delta" => "citations_delta",
        "text_signature" => "text_signature",
        _ => "other",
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
    let Some(options) = parse_arguments() else {
        println!(
            "provider=unknown model=unknown status=failed stage=arguments reason=invalid_arguments tool_result_ok=false"
        );
        return ExitCode::FAILURE;
    };
    match Box::pin(run(&options)).await {
        Ok(summary) => {
            println!(
                "provider={} model={} status=success stage=complete tool_result_ok={}",
                options.provider, options.model, summary.tool_result_ok
            );
            println!(
                "evidence_summary db={} attempt_count={} tool_call_count={}",
                DATABASE_FILE,
                summary.attempt_count,
                summary.tool_calls.len()
            );
            println!("run_id={}", summary.run);
            for (attempt, state, route) in &summary.attempts {
                let source = if summary.injected_attempt == Some(*attempt) {
                    "injected"
                } else {
                    "live"
                };
                println!(
                    "attempt_row source={source} attempt={attempt} state={state:?} route={route}"
                );
            }
            for usage in &summary.usages {
                let (input, output, cache_read, cache_write) = usage.tokens.map_or(
                    (
                        "none".to_owned(),
                        "none".to_owned(),
                        "none".to_owned(),
                        "none".to_owned(),
                    ),
                    |tokens| {
                        (
                            tokens.input.to_string(),
                            tokens.output.to_string(),
                            tokens.cache_read.map_or_else(
                                || "not reported".to_owned(),
                                |value| value.to_string(),
                            ),
                            tokens.cache_write.map_or_else(
                                || "not reported".to_owned(),
                                |value| value.to_string(),
                            ),
                        )
                    },
                );
                let (cost_micros, currency) = usage
                    .cost
                    .as_ref()
                    .map_or(("none".to_owned(), "none".to_owned()), |cost| {
                        (cost.micros.to_string(), cost.currency.as_str().to_owned())
                    });
                let source = if summary.injected_attempt == Some(usage.attempt) {
                    "injected"
                } else {
                    "live"
                };
                println!(
                    "usage_row source={source} attempt={} provider={} model={} status={:?} input_tokens={} output_tokens={} cache_read_tokens={} cache_write_tokens={} cost_micros={} currency={} price_catalog_revision={}",
                    usage.attempt,
                    usage.route.provider,
                    usage.route.model,
                    usage.status,
                    input,
                    output,
                    cache_read,
                    cache_write,
                    cost_micros,
                    currency,
                    usage
                        .route
                        .price_catalog_revision
                        .as_deref()
                        .unwrap_or("none")
                );
            }
            for (call_id, result) in &summary.tool_calls {
                println!("tool_call_row source=live call_id={call_id} result={result}");
            }
            ExitCode::SUCCESS
        }
        Err(failure) => {
            println!(
                "provider={} model={} status=failed stage={} reason={} tool_result_ok=false",
                options.provider,
                options.model,
                failure.stage,
                failure.reason.render()
            );
            ExitCode::FAILURE
        }
    }
}

fn parse_arguments() -> Option<Options> {
    let mut args = std::env::args().skip(1);
    let mut provider = None;
    let mut model = None;
    let mut evidence_dir = None;
    let mut fallback_proof = false;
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
            "--evidence-dir" if evidence_dir.is_none() => {
                let path = PathBuf::from(args.next()?);
                if path.as_os_str().is_empty() {
                    return None;
                }
                evidence_dir = Some(path);
            }
            "--fallback-proof" if !fallback_proof => fallback_proof = true,
            _ => return None,
        }
    }
    let provider = provider?;
    let model = model.unwrap_or_else(|| model_for(provider).to_owned());
    if fallback_proof && (provider != "openai" || model != OPENAI_MODEL || evidence_dir.is_none()) {
        return None;
    }
    Some(Options {
        provider,
        model,
        evidence_dir,
        fallback_proof,
    })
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

#[allow(clippy::too_many_lines)]
async fn sign_in(
    provider: &'static str,
) -> Result<(ProviderId, CredentialRef, Arc<dyn Provider>), Failure> {
    let provider_id = ProviderId::from(provider);
    match provider {
        "openai" => {
            let sessions = Arc::new(OpenAiSiwcSessionManager::new().map_err(|error| Failure {
                stage: "sign_in",
                reason: openai_siwc_failure_reason(&error),
            })?);
            let existing_reference = std::env::var(OPENAI_CREDENTIAL_REF_ENV)
                .ok()
                .filter(|value| !value.trim().is_empty() && value.len() <= 512)
                .map(|value| CredentialRef::from(value.as_str()));
            let saved_reference = if let Some(reference) = existing_reference.as_ref() {
                match sessions.valid_access_token(reference).await {
                    Ok(_) => Some(reference.clone()),
                    Err(error) if error.is_keychain_denied() => {
                        return Err(Failure {
                            stage: "sign_in",
                            reason: FailureReason::KeychainDenied,
                        });
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            if let Some(reference) = saved_reference {
                let adapter: Arc<dyn Provider> =
                    Arc::new(OpenAiAdapter::with_siwc(provider_id.clone(), sessions));
                println!("provider={provider} auth=reused_saved_hull_session");
                return Ok((provider_id, reference, adapter));
            }
            println!(
                "provider={provider} auth=consent_required reason={}",
                if existing_reference.is_some() {
                    "saved_session_unavailable"
                } else {
                    "registration_selector_missing"
                }
            );
            let attempt = sessions
                .begin_sign_in(existing_reference)
                .await
                .map_err(|error| Failure {
                    stage: "sign_in",
                    reason: openai_siwc_failure_reason(&error),
                })?;
            println!("provider={provider} status=waiting_for_Tayo_browser_consent");
            open_browser(attempt.authorization_url().as_str()).map_err(|()| Failure {
                stage: "sign_in",
                reason: FailureReason::BrowserOpenFailed,
            })?;
            let credential = sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|error| Failure {
                    stage: "sign_in",
                    reason: openai_siwc_failure_reason(&error),
                })?;
            let adapter: Arc<dyn Provider> =
                Arc::new(OpenAiAdapter::with_siwc(provider_id.clone(), sessions));
            Ok((provider_id, credential, adapter))
        }
        "anthropic" => {
            let sessions =
                Arc::new(
                    AnthropicOAuthSessionManager::new().map_err(|error| Failure {
                        stage: "sign_in",
                        reason: anthropic_oauth_failure_reason(&error),
                    })?,
                );
            let credential = CredentialRef::from("live-auth-proof-anthropic");
            let saved_session_valid = match sessions.valid_access_token(&credential).await {
                Ok(_) => true,
                Err(error) if error.is_keychain_denied() => {
                    return Err(Failure {
                        stage: "sign_in",
                        reason: FailureReason::KeychainDenied,
                    });
                }
                Err(_) => false,
            };
            if saved_session_valid {
                let adapter: Arc<dyn Provider> = Arc::new(
                    AnthropicAdapter::with_subscription_oauth(provider_id.clone(), sessions),
                );
                println!("provider={provider} auth=reused_saved_hull_session");
                return Ok((provider_id, credential, adapter));
            }
            println!("provider={provider} auth=consent_required reason=saved_session_unavailable");
            let attempt = sessions
                .begin_sign_in(credential.clone())
                .await
                .map_err(|error| Failure {
                    stage: "sign_in",
                    reason: anthropic_oauth_failure_reason(&error),
                })?;
            println!("provider={provider} status=waiting_for_Tayo_browser_consent");
            open_browser(attempt.authorization_url().as_str()).map_err(|()| Failure {
                stage: "sign_in",
                reason: FailureReason::BrowserOpenFailed,
            })?;
            sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|error| Failure {
                    stage: "sign_in",
                    reason: anthropic_oauth_failure_reason(&error),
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
async fn run(options: &Options) -> Result<ProofSummary, Failure> {
    let provider = options.provider;
    let model = options.model.as_str();
    let setup_failure = || Failure {
        stage: "setup",
        reason: FailureReason::SetupFailed,
    };
    let evidence_root = if let Some(path) = &options.evidence_dir {
        fs::create_dir_all(path).map_err(|_| setup_failure())?;
        if fs::read_dir(path)
            .map_err(|_| setup_failure())?
            .next()
            .is_some()
        {
            return Err(setup_failure());
        }
        EvidenceRoot {
            path: path.clone(),
            _temporary: None,
        }
    } else {
        let temporary = tempfile::tempdir().map_err(|_| setup_failure())?;
        EvidenceRoot {
            path: temporary.path().to_path_buf(),
            _temporary: Some(temporary),
        }
    };
    let root = &evidence_root.path;
    let (provider_id, credential, live_adapter) = sign_in(provider).await?;
    let project_root = root.join("project");
    fs::create_dir_all(&project_root).map_err(|_| setup_failure())?;
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let first_attempt = AttemptId::new();
    let second_attempt = AttemptId::new();
    let route_id = RouteId::from("live-auth-proof-route");
    let primary_route_id = RouteId::from("live-auth-proof-primary");
    let secondary_route_id = RouteId::from("live-auth-proof-secondary");
    let base_url = if provider == "openai" {
        "https://api.openai.com/v1"
    } else {
        "https://api.anthropic.com"
    };
    let route_capabilities = RouteCapabilities {
        required: CapabilityRequirements::from_iter([Capability::Streaming, Capability::ToolCalls]),
        available: CapabilityAvailability::from_iter([
            Capability::Streaming,
            Capability::ToolCalls,
        ]),
    };
    let routes = if options.fallback_proof {
        vec![
            Route::new(
                primary_route_id.clone(),
                provider_id.clone(),
                base_url,
                model,
                Some(credential.clone()),
                route_capabilities.clone(),
            ),
            Route::new(
                secondary_route_id.clone(),
                provider_id.clone(),
                base_url,
                model,
                Some(credential),
                route_capabilities,
            ),
        ]
    } else {
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            base_url,
            model,
            Some(credential),
            route_capabilities,
        )]
    };
    let adapter = if options.fallback_proof {
        Arc::new(InjectedTransientThenLive {
            live: live_adapter,
            calls: AtomicUsize::new(0),
        }) as Arc<dyn Provider>
    } else {
        live_adapter
    };
    let database = root.join(DATABASE_FILE);
    let runtime = Runtime::new_with_tools(
        Store::open(&database).map_err(|_| setup_failure())?,
        root.join("artifacts"),
        routes,
        vec![ProviderRegistration {
            id: provider_id.clone(),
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
            root: Some(std::env::temp_dir()),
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

    let command_id = CommandId::new();
    let scope = Scope::new(project, None, None).map_err(|_| setup_failure())?;
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/live-auth-proof.toml").map_err(|_| setup_failure())?,
        ContentHash::sha256(b"live-auth-proof"),
    );
    let messages = vec![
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
                text: format!(
                    "Call project.write_file once to create proof.txt with the exact content `{PROOF_CONTENT}`. Then finish."
                ),
            }],
        ),
    ];
    let command = if options.fallback_proof {
        RuntimeCommand::GenerateRoutes {
            command_id,
            run,
            task,
            scope,
            owner,
            routes: vec![
                (first_attempt, primary_route_id.clone()),
                (second_attempt, secondary_route_id.clone()),
            ],
            route_source,
            messages,
            max_output_tokens: Some(2048),
        }
    } else {
        RuntimeCommand::Generate {
            command_id,
            run,
            attempt: first_attempt,
            task,
            scope,
            owner,
            route: route_id,
            route_source,
            messages,
            effort: None,
            max_output_tokens: Some(2048),
        }
    };
    let generated = runtime.submit(command).await;
    let file_result_ok = generated.is_ok()
        && fs::read_to_string(project_root.join("proof.txt"))
            .is_ok_and(|text| text == PROOF_CONTENT);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .map_err(|_| Failure {
            stage: "shutdown",
            reason: FailureReason::RuntimeFailed,
        })?;
    drop(runtime);

    let reopened = Store::open(&database).map_err(|_| setup_failure())?;
    let events = reopened
        .events_after(project, EventCursor::ZERO, 10_000)
        .map_err(|_| setup_failure())?;
    let snapshot = reopened
        .startup_snapshot(project, 10_000)
        .map_err(|_| setup_failure())?;
    let attempts = snapshot
        .attempts
        .iter()
        .filter(|record| record.run == run)
        .map(|record| (record.attempt, record.state, record.route.route.clone()))
        .collect::<Vec<_>>();
    let usages = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, .. } if usage.run == run => {
                Some(usage.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let tool_calls = persisted_tool_calls(&events.events, run);
    let attempts_ok = if options.fallback_proof {
        attempts.len() == 2
            && attempts.iter().any(|(attempt, state, route)| {
                *attempt == first_attempt
                    && *state == AttemptState::Failed
                    && route == primary_route_id.as_str()
            })
            && attempts.iter().any(|(attempt, state, route)| {
                *attempt == second_attempt
                    && *state == AttemptState::Completed
                    && route == secondary_route_id.as_str()
            })
            && usages.len() == 2
            && usages.iter().any(|usage| {
                usage.attempt == first_attempt
                    && usage.status == hull_core::UsageStatus::Unknown
                    && usage.tokens.is_none()
                    && usage.cost.is_none()
            })
            && usages.iter().any(|usage| {
                usage.attempt == second_attempt
                    && usage.status == hull_core::UsageStatus::ProviderReported
                    && usage.tokens.is_some()
                    && usage.cost.is_some()
                    && usage.route.price_catalog_revision.is_some()
            })
    } else {
        attempts.len() == 1 && usages.len() == 1
    };
    let tool_result_ok = file_result_ok
        && tool_calls.len() == 1
        && tool_calls.iter().all(|(_, result)| *result == "success")
        && snapshot
            .runs
            .iter()
            .any(|record| record.context.run == run && record.state == RunState::Completed)
        && attempts_ok;
    if !tool_result_ok {
        return if let Err(hull_runtime::RuntimeError::Provider(error)) = &generated {
            Err(Failure {
                stage: "generate",
                reason: provider_failure_reason(error),
            })
        } else if generated.is_ok() && !file_result_ok {
            Err(Failure {
                stage: "tool_result",
                reason: FailureReason::ToolFormat,
            })
        } else {
            Err(Failure {
                stage: "evidence",
                reason: FailureReason::RuntimeFailed,
            })
        };
    }
    Ok(ProofSummary {
        run,
        tool_result_ok,
        attempt_count: attempts.len(),
        injected_attempt: options.fallback_proof.then_some(first_attempt),
        attempts,
        usages,
        tool_calls,
    })
}

fn persisted_tool_calls(
    events: &[hull_core::EventEnvelope],
    run: RunId,
) -> Vec<(hull_core::ToolCallId, &'static str)> {
    let intents = events.iter().filter_map(|envelope| match &envelope.event {
        hull_core::DomainEvent::EffectIntent {
            run: event_run,
            effect,
            call,
            ..
        } if *event_run == run => Some((effect, call)),
        _ => None,
    });
    intents
        .filter_map(|(effect, call)| {
            let result = events.iter().find_map(|envelope| match &envelope.event {
                hull_core::DomainEvent::EffectSettled {
                    effect: settled_effect,
                    outcome,
                } if settled_effect == effect => Some(match outcome {
                    hull_core::ToolOutcome::Success { .. } => "success",
                    hull_core::ToolOutcome::Error { .. } => "error",
                    hull_core::ToolOutcome::Denied { .. } => "denied",
                    hull_core::ToolOutcome::Unknown { .. } => "unknown",
                    hull_core::ToolOutcome::Cancelled => "cancelled",
                }),
                _ => None,
            })?;
            Some((*call, result))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        FailureReason, ProviderError, anthropic_oauth_failure_reason, openai_siwc_failure_reason,
        provider_failure_reason, safe_http_error_type, valid_model_id,
    };
    use hull_providers::ProviderProtocolDiagnostic;
    use hull_providers::adapters::{AnthropicOAuthError, OpenAiSiwcError};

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
            (ProviderError::MaxTokens, "max_tokens"),
            (ProviderError::Protocol, "protocol"),
        ];
        for (error, expected) in cases {
            assert_eq!(provider_failure_reason(&error).render(), expected);
        }
        let http_error = ProviderError::HttpResponse {
            status: 402,
            error_type: "billing_error",
            source: Box::new(ProviderError::Protocol),
        };
        assert_eq!(
            provider_failure_reason(&http_error).render(),
            "http_402_billing_error"
        );
        assert_eq!(safe_http_error_type("private body text"), "unknown");
        assert_eq!(
            FailureReason::HttpResponse {
                status: 400,
                error_type: safe_http_error_type("private body text"),
            }
            .render(),
            "http_400_unknown"
        );
    }

    #[test]
    fn typed_keychain_denials_are_distinguished_from_other_auth_failures() {
        assert_eq!(
            anthropic_oauth_failure_reason(&AnthropicOAuthError::KeychainDenied).render(),
            "keychain_denied"
        );
        assert_eq!(
            anthropic_oauth_failure_reason(&AnthropicOAuthError::Other).render(),
            "oauth_failed"
        );
        assert_eq!(
            openai_siwc_failure_reason(&OpenAiSiwcError::KeychainDenied).render(),
            "keychain_denied"
        );
        assert_eq!(
            openai_siwc_failure_reason(&OpenAiSiwcError::Other).render(),
            "oauth_failed"
        );
    }

    #[test]
    fn protocol_diagnostic_failure_reports_only_allowlisted_fields() {
        let known = ProviderError::ProtocolDiagnostic {
            diagnostic: Box::new(ProviderProtocolDiagnostic {
                http_status: Some(200),
                error_type: None,
                event_type: "content_block_delta",
                block_type: Some("thinking"),
                delta_type: Some("signature_delta"),
                event_types: vec!["message_start", "content_block_delta", "message_stop"]
                    .into_boxed_slice(),
                open_tool_blocks: 2,
                stop_reason: Some("tool_use"),
                stop_seen: true,
            }),
            source: None,
        };
        assert_eq!(
            provider_failure_reason(&known).render(),
            "protocol http_status=200 error_type=none event_type=content_block_delta block_type=thinking delta_type=signature_delta event_types=message_start,content_block_delta,message_stop open_tool_blocks=2 stop_reason=tool_use stop_seen=true"
        );

        let many_events = ProviderError::ProtocolDiagnostic {
            diagnostic: Box::new(ProviderProtocolDiagnostic {
                http_status: None,
                error_type: Some("private body text"),
                event_type: "private error text",
                block_type: Some("private block text"),
                delta_type: Some("private delta text"),
                event_types: vec![
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "message_start",
                    "error",
                ]
                .into_boxed_slice(),
                open_tool_blocks: 0,
                stop_reason: Some("private stop reason"),
                stop_seen: false,
            }),
            source: None,
        };
        let rendered = provider_failure_reason(&many_events).render();
        assert_eq!(
            rendered,
            "protocol http_status=none error_type=unknown event_type=other block_type=other delta_type=other event_types=message_start,message_start,message_start,message_start,message_start,message_start,message_start,message_start,message_start,message_start,message_start,message_start open_tool_blocks=0 stop_reason=other stop_seen=false"
        );
        assert!(!rendered.contains("private"));
    }
}
