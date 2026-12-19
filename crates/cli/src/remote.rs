//! Routes CLI commands through the running Hull app over a Unix socket in the data directory.
//!
//! The client sends its argv and working directory as one JSON line. The app parses the same
//! argv, runs the same `execute` path on its own Runtime and answers `{"ok": value}` or
//! `{"error": message}`, so output is identical to a standalone run and the UI updates through
//! normal Runtime events. With no reachable socket the CLI runs standalone.

use super::{
    CliCommand, CliError, ParseError, Runtime,
    command_project::{ProjectUse, command_project},
    execute_with_cancellation, parse_args, require_project, run_pipe_prompt,
    runtime_setup::{saved_project_id, with_data_dir},
};
use hull_runtime::ProjectRuntimeContexts;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

// Room for a 1 MiB piped prompt after JSON escaping.
const MAX_REQUEST_BYTES: u64 = 8 * 1_048_576;

#[derive(Serialize, Deserialize)]
struct Request {
    args: Vec<String>,
    cwd: PathBuf,
    /// The prompt for `hull -p`, already joined with stdin by the client.
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    early_warning: bool,
}

#[derive(Serialize, Deserialize)]
struct Response {
    ok: Option<Value>,
    error: Option<String>,
    #[serde(default)]
    warning: Option<String>,
}

fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("hull.sock")
}

/// Whether the running app can execute this command for the CLI.
#[must_use]
pub fn is_remote_command(command: &CliCommand) -> bool {
    !matches!(
        command,
        CliCommand::Run { .. } | CliCommand::Mcp | CliCommand::VoiceInstall | CliCommand::Auth(_)
    )
}

/// Runs a command in the Hull app that owns `data_dir`. Returns `None` when no app is listening,
/// so the caller can run standalone.
///
/// # Errors
/// Returns the app's error, or a connection error after the app accepted the request.
pub async fn execute_in_app(data_dir: &Path, args: &[String]) -> Result<Option<Value>, CliError> {
    request_in_app(data_dir, args, None).await
}

/// Runs one `hull -p` prompt on the CLI seat of the Hull app that owns `data_dir`. Returns `None`
/// when no app is listening, so the caller can run standalone. Once the app has the request,
/// every failure is an error, so the caller never submits the prompt a second time.
///
/// # Errors
/// Returns the app's error, or a connection error after the app accepted the request.
pub async fn execute_pipe_in_app(data_dir: &Path, prompt: &str) -> Result<Option<Value>, CliError> {
    request_in_app(data_dir, &["-p".to_owned()], Some(prompt.to_owned())).await
}

async fn request_in_app(
    data_dir: &Path,
    args: &[String],
    prompt: Option<String>,
) -> Result<Option<Value>, CliError> {
    let stream = match UnixStream::connect(socket_path(data_dir)).await {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(CliError(format!("connect to the Hull app: {error}"))),
    };
    let cwd = std::env::current_dir()
        .map_err(|error| CliError(format!("read current directory: {error}")))?;
    let mut request = serde_json::to_vec(&Request {
        args: args.to_vec(),
        cwd,
        prompt,
        early_warning: true,
    })
    .map_err(|error| super::json_error(&error))?;
    request.push(b'\n');
    let (read, mut write) = stream.into_split();
    let io_error = |error: std::io::Error| CliError(format!("talk to the Hull app: {error}"));
    write.write_all(&request).await.map_err(io_error)?;
    // Keep the write side open until any upgrade warning has been shown.
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    reader.read_line(&mut line).await.map_err(io_error)?;
    let mut response: Response = serde_json::from_str(&line)
        .map_err(|_| CliError("the Hull app closed the connection without answering".into()))?;
    if response.ok.is_none()
        && response.error.is_none()
        && let Some(warning) = response.warning.take()
    {
        eprintln!("{warning}");
        write.write_all(b"\n").await.map_err(io_error)?;
        line.clear();
        reader.read_line(&mut line).await.map_err(io_error)?;
        response = serde_json::from_str(&line)
            .map_err(|_| CliError("the Hull app closed the connection without answering".into()))?;
    }
    if let Some(warning) = response.warning {
        eprintln!("{warning}");
    }
    match (response.ok, response.error) {
        (Some(value), None) => Ok(Some(value)),
        (_, error) => {
            Err(CliError(error.unwrap_or_else(|| {
                "the Hull app sent an empty answer".into()
            })))
        }
    }
}

/// Serves CLI requests for the app that owns `data_dir` until `cancellation` fires.
///
/// The caller holds the Store lock, so a socket left by a crashed app is stale and replaced.
/// The socket is private to the user and removed on shutdown.
///
/// # Errors
/// Returns an error when the socket cannot be bound.
pub async fn serve_cli(
    runtime: Runtime,
    contexts: Arc<ProjectRuntimeContexts>,
    data_dir: PathBuf,
    cancellation: CancellationToken,
) -> std::io::Result<()> {
    let path = socket_path(&data_dir);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(&path)?;
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).await?;
    }
    let connections = TaskTracker::new();
    loop {
        tokio::select! {
            () = cancellation.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let (runtime, contexts, data_dir, cancellation) =
                        (runtime.clone(), contexts.clone(), data_dir.clone(), cancellation.clone());
                    connections.spawn(async move {
                        if let Err(error) = handle(stream, &runtime, &contexts, &data_dir, cancellation).await {
                            tracing::warn!(%error, "CLI connection failed");
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, "CLI socket accept failed");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            },
        }
    }
    connections.close();
    connections.wait().await;
    tokio::fs::remove_file(&path).await
}

async fn handle(
    stream: UnixStream,
    runtime: &Runtime,
    contexts: &ProjectRuntimeContexts,
    data_dir: &Path,
    cancellation: CancellationToken,
) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    let mut reader = BufReader::new(read.take(MAX_REQUEST_BYTES));
    tokio::select! {
        () = cancellation.cancelled() => {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "CLI server is shutting down",
            ));
        }
        result = reader.read_line(&mut line) => {
            let _ = result?;
        }
    }
    let warning = runtime
        .has_legacy_turn_limits()
        .await
        .map_err(std::io::Error::other)?
        .then_some(hull_runtime::LEGACY_TURN_LIMIT_WARNING);
    let early_warning =
        serde_json::from_str::<Request>(&line).is_ok_and(|request| request.early_warning);
    if let Some(warning) = warning.filter(|_| early_warning) {
        write
            .write_all(json!({"warning": warning}).to_string().as_bytes())
            .await?;
        write.write_all(b"\n").await?;
        let mut acknowledged = String::new();
        tokio::select! {
            () = cancellation.cancelled() => return Err(std::io::Error::new(ErrorKind::ConnectionAborted, "CLI server is shutting down")),
            result = reader.read_line(&mut acknowledged) => {
                if result? == 0 {
                    return Err(std::io::Error::new(ErrorKind::ConnectionAborted, "CLI disconnected before receiving warning"));
                }
            }
        }
    }
    let read = reader.into_inner().into_inner();
    let response = respond(
        &line,
        read,
        runtime,
        contexts,
        data_dir,
        cancellation.clone(),
    )
    .await;

    let response = match response {
        Ok(value) => json!({ "ok": value, "warning": warning.filter(|_| !early_warning) }),
        Err(error) => {
            json!({ "error": error.to_string(), "warning": warning.filter(|_| !early_warning) })
        }
    };
    tokio::select! {
        () = cancellation.cancelled() => Err(std::io::Error::new(
            ErrorKind::ConnectionAborted,
            "CLI server is shutting down",
        )),
        result = async {
            write.write_all(response.to_string().as_bytes()).await?;
            write.write_all(b"\n").await?;
            write.shutdown().await
        } => result,
    }
}

async fn respond(
    line: &str,
    mut read: tokio::net::unix::OwnedReadHalf,
    runtime: &Runtime,
    contexts: &ProjectRuntimeContexts,
    data_dir: &Path,
    cancellation: CancellationToken,
) -> Result<Value, CliError> {
    let request: Request =
        serde_json::from_str(line).map_err(|_| CliError("invalid CLI request".into()))?;
    let mut command = match parse_args(&request.args) {
        Ok(parsed) => parsed.command,
        Err(ParseError::Usage(message) | ParseError::Display(message)) => {
            return Err(CliError(message));
        }
        Err(ParseError::Invalid(error)) => return Err(CliError(error.to_string())),
    };
    if !is_remote_command(&command) {
        return Err(CliError(
            "this command runs in the terminal, not the app".into(),
        ));
    }
    if let CliCommand::Pipe { prompt, .. } = &mut command {
        *prompt = request.prompt;
    }
    let saved = with_data_dir(data_dir, saved_project_id).await?;
    let project = command_project(runtime, data_dir, saved, &command, request.cwd).await?;
    if ProjectUse::of(&command) != ProjectUse::Read {
        let project = require_project(project)?;
        contexts.ensure(project).await.map_err(CliError)?;
        if let Err(error) = runtime.ensure_default_project_lead(project).await {
            tracing::warn!(%error, "lead team management is unavailable for a CLI request");
        }
    }
    // A `hull -p` prompt ends when the client closes its end (Ctrl-C); the prompt's run is the
    // only thing stopped. Any other request runs to completion.
    let gone = cancellation.child_token();
    let ends_with_client = matches!(command, CliCommand::Pipe { .. });
    let watcher = ends_with_client.then(|| {
        let gone = gone.clone();
        tokio::spawn(async move {
            // EOF, stray bytes or an error all mean the client is gone.
            _ = read.read(&mut [0_u8; 1]).await;
            gone.cancel();
        })
    });
    let artifact_root = data_dir.join("artifacts");
    let result = match &command {
        CliCommand::Pipe {
            prompt: Some(prompt),
            ..
        } => {
            let project = require_project(project)?;
            run_pipe_prompt(runtime, project, data_dir, prompt, &gone).await
        }
        _ => execute_with_cancellation(runtime, project, &artifact_root, &command, gone).await,
    };
    if let Some(watcher) = watcher {
        watcher.abort();
    }
    result
}

#[cfg(test)]
mod tests;
