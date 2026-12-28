//! Routes CLI commands through the running Hull app over a local socket or Windows named pipe.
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
use serde_json::Value;
#[cfg(unix)]
use serde_json::json;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{io::ErrorKind, sync::Arc};
use tokio::io::{AsyncRead, AsyncReadExt};
#[cfg(windows)]
use tokio::sync::{mpsc::UnboundedSender, oneshot};
#[cfg(unix)]
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};
use tokio_util::sync::CancellationToken;
#[cfg(unix)]
use tokio_util::task::TaskTracker;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{serve_cli, serve_cli_with_quick_entry};

// Room for a 1 MiB piped prompt after JSON escaping.
const MAX_REQUEST_BYTES: u64 = 8 * 1_048_576;

#[derive(Serialize, Deserialize)]
struct Request {
    args: Vec<String>,
    cwd: PathBuf,
    /// The prompt for `hull -p`, already joined with stdin by the client.
    #[serde(default)]
    prompt: Option<String>,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quick_entry: Option<QuickEntryRequest>,
}

/// Content sent to the desktop Quick Entry composer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickEntryRequest {
    pub source_app: Option<String>,
    pub text: Option<String>,
    pub paths: Vec<PathBuf>,
}

#[cfg(windows)]
fn resolve_quick_entry_paths(
    mut request: QuickEntryRequest,
    cwd: &Path,
) -> Result<QuickEntryRequest, CliError> {
    if !cwd.is_absolute() {
        return Err(CliError(
            "Quick Entry caller directory is not absolute".into(),
        ));
    }
    for path in &mut request.paths {
        if path.is_relative() {
            *path = cwd.join(&*path);
        }
    }
    Ok(request)
}

/// One request to the UI, with an acknowledgement after the popup is shown.
#[cfg(windows)]
pub struct QuickEntryIntent {
    pub request: QuickEntryRequest,
    confirmation: oneshot::Sender<bool>,
}

#[cfg(windows)]
impl QuickEntryIntent {
    /// Confirms whether the UI was able to show the popup.
    pub fn confirm(self, shown: bool) {
        let _ = self.confirmation.send(shown);
    }
}

#[derive(Serialize, Deserialize)]
struct Response {
    ok: Option<Value>,
    error: Option<String>,
}

#[cfg(unix)]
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

/// Shows the running Windows app's Quick Entry composer.
/// Returns `None` when no app is listening.
///
/// # Errors
/// Returns an error if a connection fails or the desktop cannot show the composer.
#[cfg(windows)]
pub async fn open_quick_entry_in_app(
    data_dir: &Path,
    request: QuickEntryRequest,
) -> Result<Option<Value>, CliError> {
    windows::execute_quick_entry_in_app(data_dir, request).await
}

#[cfg(unix)]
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
    })
    .map_err(|error| super::json_error(&error))?;
    request.push(b'\n');
    let (read, mut write) = stream.into_split();
    let io_error = |error: std::io::Error| CliError(format!("talk to the Hull app: {error}"));
    write.write_all(&request).await.map_err(io_error)?;
    // A prompting client keeps its side open so the app can see it give up (Ctrl-C).
    // Every other request half-closes, and the app finishes it whether or not the client stays.
    if !prompts(args) {
        write.shutdown().await.map_err(io_error)?;
    }
    let mut line = String::new();
    BufReader::new(read)
        .read_line(&mut line)
        .await
        .map_err(io_error)?;
    let response: Response = serde_json::from_str(&line)
        .map_err(|_| CliError("the Hull app closed the connection without answering".into()))?;
    match (response.ok, response.error) {
        (Some(value), None) => Ok(Some(value)),
        (_, error) => {
            Err(CliError(error.unwrap_or_else(|| {
                "the Hull app sent an empty answer".into()
            })))
        }
    }
}

#[cfg(windows)]
use windows::execute_in_app as request_in_app;

/// Serves CLI requests for the app that owns `data_dir` until `cancellation` fires.
///
/// The caller holds the Store lock, so a socket left by a crashed app is stale and replaced.
/// The socket is private to the user and removed on shutdown.
///
/// # Errors
/// Returns an error when the socket cannot be bound.
#[cfg(unix)]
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

#[cfg(unix)]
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
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.to_string() }),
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

#[cfg(unix)]
fn prompts(args: &[String]) -> bool {
    matches!(
        parse_args(args).map(|parsed| parsed.command),
        Ok(CliCommand::Pipe { .. })
    )
}

async fn respond<R: AsyncRead + Unpin + Send + 'static>(
    line: &str,
    mut read: R,
    runtime: &Runtime,
    contexts: &ProjectRuntimeContexts,
    data_dir: &Path,
    cancellation: CancellationToken,
    #[cfg(windows)] quick_entry: Option<&UnboundedSender<QuickEntryIntent>>,
) -> Result<Value, CliError> {
    let request: Request =
        serde_json::from_str(line).map_err(|_| CliError("invalid CLI request".into()))?;
    #[cfg(windows)]
    if let Some(entry) = request.quick_entry {
        if !request.args.is_empty() || request.prompt.is_some() {
            return Err(CliError("invalid Quick Entry request".into()));
        }
        let entry = resolve_quick_entry_paths(entry, &request.cwd)?;
        return show_quick_entry(entry, quick_entry, cancellation).await;
    }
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

#[cfg(all(test, unix))]
mod tests;

#[cfg(windows)]
async fn show_quick_entry(
    request: QuickEntryRequest,
    quick_entry: Option<&UnboundedSender<QuickEntryIntent>>,
    cancellation: CancellationToken,
) -> Result<Value, CliError> {
    let (confirmation, shown) = oneshot::channel();
    quick_entry
        .ok_or_else(|| CliError("the Hull app cannot open Quick Entry".into()))?
        .send(QuickEntryIntent {
            request,
            confirmation,
        })
        .map_err(|_| CliError("the Hull app stopped listening for Quick Entry".into()))?;
    let shown = tokio::select! {
        () = cancellation.cancelled() => return Err(CliError("the Hull app is closing".into())),
        result = tokio::time::timeout(std::time::Duration::from_secs(30), shown) => result
            .map_err(|_| CliError("the Hull app did not confirm Quick Entry".into()))?
            .map_err(|_| CliError("the Hull app closed before showing Quick Entry".into()))?,
    };
    if !shown {
        return Err(CliError("the Hull app could not show Quick Entry".into()));
    }
    Ok(serde_json::json!({ "queued": true }))
}
