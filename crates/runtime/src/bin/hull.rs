use std::{
    env,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    process::ExitCode,
};

use hull_runtime::{
    auth::{self, AuthCommand, AuthProvider},
    cli::{self, CliCommand},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> ExitCode {
    hull_runtime::diagnostics::init();
    match Box::pin(run()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err((message, json_output)) => {
            if env::args().any(|arg| arg == "-p") && env::args().any(|arg| arg == "--output-format")
            {
                println!(
                    "{}",
                    cli::render_stream_event(&json!({"type": "error", "message": message}))
                        .unwrap_or_else(|_| {
                            "{\"type\":\"error\",\"message\":\"pipe mode failed\"}".into()
                        })
                );
                return ExitCode::FAILURE;
            }
            let rendered = if json_output {
                json!({ "error": message }).to_string()
            } else {
                format!("hull: {message}")
            };
            eprintln!("{rendered}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), (String, bool)> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let json_output = args.iter().any(|arg| arg == "--json");
    if args.first().is_some_and(|arg| arg == "auth") {
        let auth_args = args
            .iter()
            .filter(|arg| *arg != "--json")
            .cloned()
            .collect::<Vec<_>>();
        let command =
            auth::parse_args(&auth_args).map_err(|error| (error.to_string(), json_output))?;
        let data_dir = env::var_os("HULL_DATA_DIR")
            .map(PathBuf::from)
            .map_or_else(cli::default_data_dir, Ok)
            .map_err(|error| (error.to_string(), json_output))?;
        let value = execute_auth(&data_dir, command)
            .await
            .map_err(|error| (error.clone(), json_output))?;
        println!(
            "{}",
            cli::render_output(&value, json_output)
                .map_err(|error| (error.to_string(), json_output))?
        );
        return Ok(());
    }
    let request = cli::parse_args(&args)
        .map_err(|error| (error.to_string(), args.iter().any(|arg| arg == "--json")))?;
    let json_output = request.json;
    let data_dir = env::var_os("HULL_DATA_DIR")
        .map(PathBuf::from)
        .map_or_else(cli::default_data_dir, Ok)
        .map_err(|error| (error.to_string(), json_output))?;
    if request.command == CliCommand::VoiceInstall {
        return install_voice_model(&data_dir, json_output).await;
    }
    let _headless_keychain_guard = cli::suppress_keychain_prompts_for_command(&request.command)
        .map_err(|error| (error.to_string(), json_output))?;
    if let CliCommand::Pipe {
        prompt,
        output_format,
    } = &request.command
    {
        return run_pipe(&data_dir, prompt.as_deref(), *output_format).await;
    }
    let artifact_root = data_dir.join("artifacts");
    let opened = if matches!(&request.command, CliCommand::WorkCreate { .. }) {
        cli::open_runtime_for_work_create(&data_dir).await
    } else {
        cli::open_runtime(&data_dir).await
    };
    let (runtime, project) = opened.map_err(|error| (error.to_string(), json_output))?;

    if let CliCommand::Run { idle_after_seconds } = request.command {
        cli::run_foreground(&runtime, project, &data_dir, idle_after_seconds)
            .await
            .map_err(|error| (error.to_string(), json_output))?;
        let value = json!({ "project": project, "running": false, "stopped": true });
        println!(
            "{}",
            cli::render_output(&value, json_output)
                .map_err(|error| (error.to_string(), json_output))?
        );
        return Ok(());
    }

    let value = if matches!(&request.command, CliCommand::SeatTranscript { .. }) {
        let cancellation = CancellationToken::new();
        let execution = cli::execute_with_cancellation(
            &runtime,
            project,
            &artifact_root,
            &request.command,
            cancellation.clone(),
        );
        tokio::pin!(execution);
        tokio::select! {
            result = &mut execution => result,
            signal = tokio::signal::ctrl_c() => {
                match signal {
                    Ok(()) => {
                        cancellation.cancel();
                        execution.await
                    }
                    Err(error) => Err(cli::CliError(format!("wait for interrupt: {error}"))),
                }
            }
        }
    } else {
        cli::execute(&runtime, project, &artifact_root, &request.command).await
    }
    .map_err(|error| (error.to_string(), json_output));
    let shutdown = runtime.shutdown(hull_runtime::ShutdownMode::Drain).await;
    let value = value?;
    shutdown.map_err(|error| (error.to_string(), json_output))?;
    println!(
        "{}",
        cli::render_output(&value, json_output)
            .map_err(|error| (error.to_string(), json_output))?
    );
    Ok(())
}

async fn install_voice_model(data_dir: &Path, json_output: bool) -> Result<(), (String, bool)> {
    let cancellation = CancellationToken::new();
    let artifact_root = data_dir.join("artifacts");
    let installation = hull_runtime::voice_model_install::install_voice_model(
        &artifact_root,
        cancellation.clone(),
    );
    tokio::pin!(installation);
    let result = tokio::select! {
        result = &mut installation => result,
        signal = tokio::signal::ctrl_c() => match signal {
            Ok(()) => {
                cancellation.cancel();
                installation.await
            }
            Err(_) => installation.await,
        }
    };
    let installed = result.map_err(|error| (error.to_string(), json_output))?;
    let value = json!({
        "model": "parakeet-v3-int8",
        "installed": installed,
        "license": "CC BY 4.0",
    });
    println!(
        "{}",
        cli::render_output(&value, json_output)
            .map_err(|error| (error.to_string(), json_output))?
    );
    Ok(())
}

async fn run_pipe(
    data_dir: &Path,
    prompt: Option<&str>,
    output_format: cli::PipeOutputFormat,
) -> Result<(), (String, bool)> {
    let json_output = false;
    let _lock =
        cli::PipeRunLock::acquire(data_dir).map_err(|error| (error.to_string(), json_output))?;
    let mut stdin = String::new();
    if prompt.is_none() && !std::io::stdin().is_terminal() {
        std::io::stdin()
            .read_to_string(&mut stdin)
            .map_err(|error| (format!("read pipe input: {error}"), json_output))?;
    }
    let prompt = cli::resolve_pipe_input(prompt, &stdin)
        .map_err(|error| (error.to_string(), json_output))?;
    let artifact_root = data_dir.join("artifacts");
    let (runtime, project) = cli::open_runtime(data_dir)
        .await
        .map_err(|error| (error.to_string(), json_output))?;
    eprintln!("Running one task on the Hull CLI seat...");
    let result = cli::run_pipe_prompt(&runtime, project, data_dir, &artifact_root, &prompt)
        .await
        .map_err(|error| (error.to_string(), json_output));
    let shutdown = runtime.shutdown(hull_runtime::ShutdownMode::Drain).await;
    let result = result?;
    shutdown.map_err(|error| (error.to_string(), json_output))?;
    if output_format == cli::PipeOutputFormat::StreamJson {
        for event in result["events"].as_array().into_iter().flatten() {
            println!(
                "{}",
                cli::render_stream_event(event)
                    .map_err(|error| (error.to_string(), json_output))?
            );
        }
    } else {
        for event in result["events"].as_array().into_iter().flatten() {
            if event["type"] == "tool_call" {
                eprintln!(
                    "{}",
                    cli::render_stream_event(event)
                        .map_err(|error| (error.to_string(), json_output))?
                );
            }
        }
        println!("{}", result["answer"].as_str().unwrap_or_default());
    }
    Ok(())
}

async fn execute_auth(
    data_dir: &std::path::Path,
    command: AuthCommand,
) -> Result<serde_json::Value, String> {
    use hull_runtime::{configured_oauth_profiles, initialize_host_provider_routes};

    if matches!(&command, AuthCommand::Login { .. }) {
        initialize_host_provider_routes(data_dir)
            .map_err(|_| "could not initialize provider route configuration".to_owned())?;
    }

    let profiles = configured_oauth_profiles(data_dir)
        .map_err(|_| "provider route configuration is invalid".to_owned())?;
    match command {
        AuthCommand::Status => {
            let mut statuses = Vec::with_capacity(profiles.len().max(2));
            for provider in [AuthProvider::OpenAi, AuthProvider::Anthropic] {
                let provider_profiles = profiles
                    .iter()
                    .filter(|profile| profile.provider == provider)
                    .collect::<Vec<_>>();
                if provider_profiles.is_empty() {
                    statuses.push(json!({
                        "provider": provider_name(provider),
                        "route": null,
                        "configured": false,
                        "signed_in": false,
                        "expires_at_unix_seconds": null,
                    }));
                    continue;
                }
                for profile in provider_profiles {
                    let observation = auth::observe_oauth_profile_credentials(
                        data_dir,
                        profile.provider,
                        &profile.route_id,
                    )
                    .await;
                    let has_saved_session = match observation.state {
                        auth::OAuthCredentialObservationState::NoSavedSession => false,
                        auth::OAuthCredentialObservationState::SavedSession { .. } => true,
                        auth::OAuthCredentialObservationState::LookupUnavailable { .. }
                        | auth::OAuthCredentialObservationState::Uninspectable { .. } => {
                            return Err("could not inspect OAuth credential status".to_owned());
                        }
                    };
                    statuses.push(json!({
                        "provider": provider_name(observation.provider),
                        "route": observation.route_id,
                        "configured": true,
                        // Preserve the legacy boolean only when local inspection produced a known result.
                        "signed_in": has_saved_session,
                        "has_saved_session": has_saved_session,
                        "expires_at_unix_seconds": match observation.state {
                            auth::OAuthCredentialObservationState::SavedSession {
                                access_token_expires_at_unix_seconds,
                                ..
                            } => Some(access_token_expires_at_unix_seconds),
                            _ => None,
                        },
                        "credential_observation": {
                            "observed_at_unix_seconds": observation.observed_at_unix_seconds,
                            "result": observation.state,
                        },
                    }));
                }
            }
            Ok(json!({"providers": statuses}))
        }
        AuthCommand::Login { provider, route } => {
            let profile = select_profile(&profiles, provider, route.as_deref())?;
            auth::login(data_dir, provider, &profile.route_id)
                .await
                .map_err(|error| error.to_string())?;
            Ok(
                json!({"provider": provider_name(provider), "route": profile.route_id, "signed_in": true}),
            )
        }
        AuthCommand::Logout { provider, route } => {
            let profile = select_profile(&profiles, provider, route.as_deref())?;
            auth::logout(data_dir, provider, &profile.route_id)
                .await
                .map_err(|error| error.to_string())?;
            Ok(
                json!({"provider": provider_name(provider), "route": profile.route_id, "signed_in": false}),
            )
        }
    }
}

fn select_profile<'a>(
    profiles: &'a [hull_runtime::OAuthRouteProfile],
    provider: AuthProvider,
    route: Option<&str>,
) -> Result<&'a hull_runtime::OAuthRouteProfile, String> {
    let matching = profiles
        .iter()
        .filter(|profile| {
            profile.provider == provider && route.is_none_or(|route| profile.route_id == route)
        })
        .collect::<Vec<_>>();
    match matching.as_slice() {
        [profile] => Ok(profile),
        [] => Err(
            "no matching OAuth route is configured; configure provider-routes.json first".into(),
        ),
        _ => Err("multiple OAuth routes are configured; specify --route ROUTE".into()),
    }
}

fn provider_name(provider: AuthProvider) -> &'static str {
    match provider {
        AuthProvider::OpenAi => "openai",
        AuthProvider::Anthropic => "anthropic",
    }
}
