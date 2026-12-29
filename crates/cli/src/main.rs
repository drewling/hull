mod pipe_command;
#[cfg(debug_assertions)]
mod startup_env;
// Only dev builds read `.env`. Naming its parser in the others keeps the unused-dependency lint quiet.
#[cfg(not(debug_assertions))]
use dotenvy as _;
use pipe_command::run_pipe;

use std::{
    env,
    path::{Path, PathBuf},
    process::ExitCode,
};

use hull_cli::{self as cli, AuthCommand, CliCommand, ParseError};
use hull_runtime::auth::{self, AuthProvider};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

const USAGE_EXIT: u8 = 2;
const DEFAULT_LOG_FILTER: &str = "hull_runtime=info,hull_providers=info,hull_mcp=info";

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let json_output = args.iter().any(|arg| arg == "--json");
    let request = match cli::parse_args(&args) {
        Ok(request) => request,
        Err(ParseError::Display(text)) => {
            print!("{text}");
            return ExitCode::SUCCESS;
        }
        Err(ParseError::Usage(message)) => return fail(&args, &message, json_output, USAGE_EXIT),
        Err(ParseError::Invalid(error)) => {
            return fail(&args, &error.to_string(), json_output, 1);
        }
    };
    #[cfg(debug_assertions)]
    if let Err(error) = unsafe { startup_env::load_startup_dotenv() } {
        eprintln!("hull: {error}");
    }
    let (pipe_mode, verbose) = match &request.command {
        CliCommand::Pipe { verbose, .. } => (true, *verbose),
        _ => (false, false),
    };
    init_tracing(pipe_mode, verbose);
    match tokio_main(request, args.clone()) {
        Ok(()) => ExitCode::SUCCESS,
        Err((message, json_output)) => fail(&args, &message, json_output, 1),
    }
}

// A valid RUST_LOG stays authoritative. Pipe mode logs errors only unless verbose.
fn init_tracing(pipe_mode: bool, verbose: bool) {
    let default_filter = if pipe_mode && !verbose {
        "error"
    } else {
        DEFAULT_LOG_FILTER
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter));
    if tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_span_events(FmtSpan::CLOSE)
        .try_init()
        .is_err()
    {
        eprintln!("could not install tracing subscriber; an existing subscriber remains active");
    }
}

// Exit 2 is a usage error, 1 anything else.
fn fail(args: &[String], message: &str, json_output: bool, exit_code: u8) -> ExitCode {
    let usage_error = exit_code == USAGE_EXIT;
    if args.iter().any(|arg| arg == "-p") && args.iter().any(|arg| arg == "--output-format") {
        println!(
            "{}",
            cli::render_stream_event(&json!({"type": "error", "message": message}))
                .unwrap_or_else(|_| "{\"type\":\"error\",\"message\":\"pipe mode failed\"}".into())
        );
        return ExitCode::FAILURE;
    }
    let rendered = if json_output {
        json!({ "error": message }).to_string()
    } else if usage_error {
        message.trim_end().to_owned()
    } else {
        format!("hull: {message}")
    };
    eprintln!("{rendered}");
    ExitCode::from(exit_code)
}

#[tokio::main]
async fn tokio_main(request: cli::CliRequest, args: Vec<String>) -> Result<(), (String, bool)> {
    Box::pin(run(request, args)).await
}

async fn run(request: cli::CliRequest, args: Vec<String>) -> Result<(), (String, bool)> {
    let json_output = request.json;
    #[cfg(windows)]
    if let CliCommand::ProfileAclMigrate { data_dir } = &request.command {
        let profile = data_dir
            .clone()
            .map_or_else(cli::default_data_dir, Ok)
            .map_err(|error| (error.to_string(), json_output))?;
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                (
                    "Windows local application data is unavailable".to_owned(),
                    json_output,
                )
            })?;
        let backup_base = local.join("Hull Profile ACL Backups");
        let result =
            hull_store::migrate_legacy_profile_acl(&profile, &backup_base).map_err(|error| {
                (
                    format!("profile ACL migration failed: {error}"),
                    json_output,
                )
            })?;
        if json_output {
            println!(
                "{}",
                json!({"profile": profile, "backup": result.backup, "entries": result.entries, "private": true})
            );
        } else if let Some(backup) = result.backup {
            println!(
                "Hull profile permissions repaired and verified. Backup: {}",
                backup.display()
            );
        } else {
            println!("Hull profile permissions are already private. No changes made.");
        }
        return Ok(());
    }
    let data_dir = env::var_os("HULL_DATA_DIR")
        .map(PathBuf::from)
        .map_or_else(cli::default_data_dir, Ok)
        .map_err(|error| (error.to_string(), json_output))?;
    if let CliCommand::Auth(command) = request.command {
        return run_auth(&data_dir, command, json_output).await;
    }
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
    if request.command == CliCommand::Mcp {
        return cli::serve_mcp(&data_dir, tokio::io::stdin(), tokio::io::stdout())
            .await
            .map_err(|error| (error.to_string(), json_output));
    }
    if cli::is_remote_command(&request.command)
        && let Some(value) = cli::execute_in_app(&data_dir, &args)
            .await
            .map_err(|error| (error.to_string(), json_output))?
    {
        println!(
            "{}",
            cli::render_output(&value, json_output)
                .map_err(|error| (error.to_string(), json_output))?
        );
        return Ok(());
    }
    if matches!(request.command, CliCommand::WorkCreate { detach: true, .. }) {
        return Err((
            "work create --detach needs Hull open to finish the work".into(),
            json_output,
        ));
    }
    let artifact_root = data_dir.join("artifacts");
    let (runtime, project) = cli::open_command_runtime(&data_dir, &request.command)
        .await
        .map_err(|error| (error.to_string(), json_output))?;

    if let CliCommand::Run { idle_after_seconds } = request.command {
        let project =
            cli::require_project(project).map_err(|error| (error.to_string(), json_output))?;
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
    let shutdown = cli::shutdown_command_runtime(&runtime).await;
    let value = value?;
    shutdown.map_err(|error| (error.to_string(), json_output))?;
    println!(
        "{}",
        cli::render_output(&value, json_output)
            .map_err(|error| (error.to_string(), json_output))?
    );
    Ok(())
}

async fn run_auth(
    data_dir: &Path,
    command: AuthCommand,
    json_output: bool,
) -> Result<(), (String, bool)> {
    let human_auth_status = matches!(&command, AuthCommand::Status { .. }) && !json_output;
    let value = execute_auth(data_dir, command)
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

async fn install_voice_model(data_dir: &Path, json_output: bool) -> Result<(), (String, bool)> {
    let cancellation = CancellationToken::new();
    let artifact_root = data_dir.join("artifacts");
    let installation = hull_voice::install_voice_model(&artifact_root, cancellation.clone(), None);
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
        AuthCommand::Status { check } => execute_auth_status(data_dir, &profiles, check).await,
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

async fn execute_auth_status(
    data_dir: &std::path::Path,
    profiles: &[hull_runtime::OAuthRouteProfile],
    check: bool,
) -> Result<serde_json::Value, String> {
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
                "has_saved_session": false,
                "status_checked": check,
                "expires_at_unix_seconds": null,
            }));
            continue;
        }
        for profile in provider_profiles {
            statuses.push(if check {
                checked_auth_profile(data_dir, profile).await?
            } else {
                metadata_auth_profile(data_dir, profile)?
            });
        }
    }
    Ok(json!({"providers": statuses}))
}

fn metadata_auth_profile(
    data_dir: &std::path::Path,
    profile: &hull_runtime::OAuthRouteProfile,
) -> Result<serde_json::Value, String> {
    let credential_reference_configured =
        auth::credential_reference_configured(data_dir, profile.provider, &profile.route_id)
            .map_err(|_| "could not inspect OAuth credential status".to_owned())?;
    Ok(json!({
        "provider": provider_name(profile.provider),
        "route": profile.route_id,
        "configured": true,
        "credential_reference_configured": credential_reference_configured,
        "status_checked": false,
        "has_saved_session": null,
        "expires_at_unix_seconds": null,
    }))
}

async fn checked_auth_profile(
    data_dir: &std::path::Path,
    profile: &hull_runtime::OAuthRouteProfile,
) -> Result<serde_json::Value, String> {
    let observation =
        auth::observe_oauth_profile_credentials(data_dir, profile.provider, &profile.route_id)
            .await;
    let has_saved_session = match observation.state {
        auth::OAuthCredentialObservationState::NoSavedSession => false,
        auth::OAuthCredentialObservationState::SavedSession { .. } => true,
        auth::OAuthCredentialObservationState::LookupUnavailable { .. }
        | auth::OAuthCredentialObservationState::Uninspectable { .. } => {
            return Err("could not inspect OAuth credential status".to_owned());
        }
    };
    Ok(json!({
        "provider": provider_name(observation.provider),
        "route": observation.route_id,
        "configured": true,
        "status_checked": true,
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
    }))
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
            // Access tokens renew on use, so their expiry is not shown.
            let description = if status
                .get("configured")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
            {
                "not configured"
            } else if status
                .get("status_checked")
                .and_then(serde_json::Value::as_bool)
                == Some(false)
                && status
                    .get("credential_reference_configured")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
            {
                "credential reference set (sign-in not checked)"
            } else if status
                .get("has_saved_session")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
            {
                "not signed in"
            } else {
                "signed in"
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

#[cfg(test)]
mod tests {
    use super::render_auth_status;
    use serde_json::json;

    #[test]
    fn auth_status_shows_sign_in_state_without_token_expiry() {
        let value = json!({
            "providers": [
                {
                    "provider": "openai",
                    "route": "main",
                    "configured": true,
                    "status_checked": true,
                    "has_saved_session": true,
                    "expires_at_unix_seconds": 4_600
                },
                {
                    "provider": "anthropic",
                    "route": null,
                    "configured": false,
                    "status_checked": false,
                    "has_saved_session": false,
                    "expires_at_unix_seconds": null
                },
                {
                "provider": "openai",
                "route": "local",
                "configured": true,
                "credential_reference_configured": true,
                "status_checked": false,
                "has_saved_session": null,
                "expires_at_unix_seconds": null
            }
            ]
        });

        assert_eq!(
            render_auth_status(&value),
            "openai (main): signed in\nanthropic: not configured\nopenai (local): credential reference set (sign-in not checked)"
        );
    }
}
