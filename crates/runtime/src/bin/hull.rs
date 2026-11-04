#[path = "hull/pipe.rs"]
mod pipe;
use pipe::run_pipe;

use std::{
    env,
    path::{Path, PathBuf},
    process::ExitCode,
};

use hull_runtime::{
    auth::{self, AuthCommand, AuthProvider},
    cli::{self, CliCommand},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if print_global_help(&args) {
        return ExitCode::SUCCESS;
    }
    if let Err(error) = unsafe { hull_runtime::startup_env::load_startup_dotenv() } {
        eprintln!("hull: {error}");
    }
    tokio_main()
}

fn print_global_help(args: &[String]) -> bool {
    match args {
        [arg] if arg == "--help" || arg == "help" => {
            println!("{}", cli::usage());
            true
        }
        [arg] if arg == "--version" => {
            println!("hull {}", env!("CARGO_PKG_VERSION"));
            true
        }
        _ => false,
    }
}

#[tokio::main]
async fn tokio_main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let pipe_mode = args.first().is_some_and(|arg| arg == "-p");
    let verbose = pipe_mode && args.iter().any(|arg| arg == "-v");
    hull_runtime::diagnostics::init_for_cli(pipe_mode, verbose);
    match Box::pin(run(args)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err((message, json_output)) => {
            let usage_error = cli::is_usage_error(&message);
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
            if usage_error {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

async fn run(args: Vec<String>) -> Result<(), (String, bool)> {
    let json_output = args.iter().any(|arg| arg == "--json");
    if print_voice_install_help(&args) {
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "auth") {
        return run_auth(&args, json_output).await;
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
    if let CliCommand::Pipe {
        prompt,
        output_format,
        verbose,
    } = &request.command
    {
        return run_pipe(&data_dir, prompt.as_deref(), *output_format, *verbose).await;
    }
    let _headless_keychain_guard = cli::suppress_keychain_prompts_for_command(&request.command)
        .map_err(|error| (error.to_string(), json_output))?;
    let artifact_root = data_dir.join("artifacts");
    let (runtime, project) = open_command_runtime(&data_dir, &request.command)
        .await
        .map_err(|error| (error.to_string(), json_output))?;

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

async fn run_auth(args: &[String], json_output: bool) -> Result<(), (String, bool)> {
    let auth_args = args
        .iter()
        .filter(|arg| *arg != "--json")
        .cloned()
        .collect::<Vec<_>>();
    let command = auth::parse_args(&auth_args).map_err(|error| (error.to_string(), json_output))?;
    let human_auth_status = matches!(&command, AuthCommand::Status) && !json_output;
    let data_dir = env::var_os("HULL_DATA_DIR")
        .map(PathBuf::from)
        .map_or_else(cli::default_data_dir, Ok)
        .map_err(|error| (error.to_string(), json_output))?;
    let value = execute_auth(&data_dir, command)
        .await
        .map_err(|error| (error.clone(), json_output))?;
    if human_auth_status {
        println!("{}", render_auth_status(&value));
    } else {
        println!(
            "{}",
            cli::render_output(&value, json_output)
                .map_err(|error| (error.to_string(), json_output))?
        );
    }
    Ok(())
}

fn print_voice_install_help(args: &[String]) -> bool {
    if !args
        .iter()
        .map(String::as_str)
        .eq(["voice", "install", "--help"])
    {
        return false;
    }
    println!(
        "Usage: hull voice install\nDownloads and installs the Parakeet v3 int8 speech recognition model.\nThe model is licensed under CC BY 4.0."
    );
    true
}

async fn open_command_runtime(
    data_dir: &Path,
    command: &CliCommand,
) -> Result<(hull_runtime::Runtime, hull_core::ProjectId), cli::CliError> {
    match command {
        CliCommand::SeatSend { text, .. }
            if cli::is_help_request(text)
                || cli::is_init_request(text)
                || cli::is_undo_request(text)
                || hull_runtime::commands::is_saved_compact_request(text) =>
        {
            cli::open_help_runtime(data_dir).await
        }
        CliCommand::WorkCreate { .. } => cli::open_runtime_for_work_create(data_dir).await,
        _ => cli::open_runtime(data_dir).await,
    }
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

fn render_auth_status(value: &serde_json::Value) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    render_auth_status_at(value, now)
}

fn render_auth_status_at(value: &serde_json::Value, now: u64) -> String {
    let Some(providers) = value.get("providers").and_then(serde_json::Value::as_array) else {
        return "Provider status is unavailable.".to_owned();
    };

    let lines = providers
        .iter()
        .map(|status| {
            let provider = status
                .get("provider")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("provider");
            let label = match status.get("route").and_then(serde_json::Value::as_str) {
                Some(route) => format!("{provider} ({route})"),
                None => provider.to_owned(),
            };
            let description = if status
                .get("configured")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
            {
                "not configured".to_owned()
            } else if status.get("signed_in").and_then(serde_json::Value::as_bool) != Some(true) {
                "not signed in".to_owned()
            } else if let Some(expires_at) = status
                .get("expires_at_unix_seconds")
                .and_then(serde_json::Value::as_u64)
            {
                format!("signed in, {}", format_auth_expiry(expires_at, now))
            } else {
                "signed in, expiry unknown".to_owned()
            };
            format!("{label}: {description}")
        })
        .collect::<Vec<_>>();

    if lines.is_empty() {
        "No provider status is available.".to_owned()
    } else {
        lines.join("\n")
    }
}

fn format_auth_expiry(expires_at: u64, now: u64) -> String {
    let remaining = expires_at.saturating_sub(now);
    if remaining == 0 {
        return "expired".to_owned();
    }
    if remaining < 60 {
        return format!("expires in {remaining}s");
    }
    if remaining < 3_600 {
        return format!("expires in {}m", remaining.div_ceil(60));
    }
    if remaining < 86_400 {
        let hours = remaining / 3_600;
        let minutes = (remaining % 3_600) / 60;
        return if minutes == 0 {
            format!("expires in {hours}h")
        } else {
            format!("expires in {hours}h {minutes}m")
        };
    }
    let days = remaining / 86_400;
    let hours = (remaining % 86_400) / 3_600;
    if hours == 0 {
        format!("expires in {days}d")
    } else {
        format!("expires in {days}d {hours}h")
    }
}

#[cfg(test)]
mod tests {
    use super::{format_auth_expiry, render_auth_status, render_auth_status_at};
    use serde_json::json;

    #[test]
    fn auth_status_shows_expiry_as_a_relative_time_without_raw_timestamps() {
        let value = json!({
            "providers": [
                {
                    "provider": "openai",
                    "route": "main",
                    "configured": true,
                    "signed_in": true,
                    "expires_at_unix_seconds": 4_600
                },
                {
                    "provider": "anthropic",
                    "route": null,
                    "configured": false,
                    "signed_in": false,
                    "expires_at_unix_seconds": null
                }
            ]
        });

        let rendered = render_auth_status_at(&value, 1_000);

        assert_eq!(
            rendered,
            "openai (main): signed in, expires in 1h\nanthropic: not configured"
        );
        assert!(!rendered.contains("expires_at_unix_seconds"));
    }

    #[test]
    fn auth_expiry_handles_expired_and_near_expiry_sessions() {
        assert_eq!(format_auth_expiry(9, 10), "expired");
        assert_eq!(format_auth_expiry(1_030, 1_000), "expires in 30s");
    }

    #[test]
    fn malformed_auth_status_degrades_to_a_short_message() {
        assert_eq!(
            render_auth_status(&json!({})),
            "Provider status is unavailable."
        );
    }
}
