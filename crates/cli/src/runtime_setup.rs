use super::{
    CliCommand, CliError, PipeOutputFormat, ProjectId, Runtime, RuntimeError,
    STORE_COORDINATOR_BUSY_MESSAGE, ShutdownMode,
    command_project::{ProjectUse, command_project, require_project},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Resolves the same per-user data directory used by the app host.
///
/// # Errors
/// Returns an error when the platform's per-user data directory cannot be resolved.
pub fn default_data_dir() -> Result<PathBuf, CliError> {
    #[cfg(windows)]
    let (variable, suffix) = ("LOCALAPPDATA", "Hull");
    #[cfg(not(windows))]
    let (variable, suffix) = ("HOME", "Library/Application Support/Hull");
    let root = env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| CliError(format!("{variable} is not set")))?;
    if cfg!(windows) && !root.is_absolute() {
        return Err(CliError(format!("{variable} must be an absolute path")));
    }
    Ok(root.join(suffix))
}

pub(super) fn user_home() -> Option<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    #[cfg(windows)]
    let home = home.or_else(env::home_dir);
    home
}

pub(super) fn ensure_data_directory(path: &Path) -> Result<(), CliError> {
    #[cfg(unix)]
    let result = fs::create_dir_all(path);
    #[cfg(windows)]
    let result =
        hull_runtime::update::windows_transaction::prepare_private_data_root(path).map(drop);
    result.map_err(|_| {
        CliError(
            "Hull could not create its data folder, so set HULL_DATA_DIR to a writable folder."
                .into(),
        )
    })
}

/// Opens Hull's data for one command and finds its project.
///
/// A reading command opens local data only: no shell environment, provider, MCP server or tool.
///
/// # Errors
/// Returns an error when the data cannot be opened, or a command that changes a project has none.
pub async fn open_command_runtime(
    data_dir: &Path,
    command: &CliCommand,
) -> Result<(Runtime, Option<ProjectId>), CliError> {
    let saved = with_data_dir(data_dir, |data_dir| {
        ensure_data_directory(data_dir)?;
        saved_project_id(data_dir)
    })
    .await?;
    let folder =
        env::current_dir().map_err(|error| CliError(format!("read current directory: {error}")))?;
    let runtime = Runtime::open_local(data_dir).await.map_err(|error| {
        if error.store_error_kind() == Some(hull_runtime::RuntimeStoreErrorKind::CoordinatorBusy) {
            CliError(STORE_COORDINATOR_BUSY_MESSAGE.into())
        } else {
            CliError(format!("open local Hull Store: {error}"))
        }
    })?;
    if let Some(backup) = runtime.data_reset().await? {
        eprintln!("Hull started with fresh data. Old data is kept in the data folder as {backup}.");
    }
    let project = command_project(&runtime, data_dir, saved, command, folder).await?;
    if ProjectUse::of(command) == ProjectUse::Read {
        return Ok((runtime, project));
    }
    // The host Runtime binds its tools and hooks to a known project, so it opens second.
    let project = require_project(project)?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    let runtime = Box::pin(open_project_host(data_dir, project)).await?;
    Ok((runtime, Some(project)))
}

/// Shuts down after a command's work, draining what is still running.
///
/// MCP servers close last, after the work is stored, so one that does not close in time is
/// reported on stderr and leaves the command's result as it was.
///
/// # Errors
/// Returns any other shutdown failure.
pub async fn shutdown_command_runtime(runtime: &Runtime) -> Result<(), RuntimeError> {
    match runtime.shutdown(ShutdownMode::Drain).await {
        Err(error @ RuntimeError::McpShutdown) => {
            eprintln!("hull: warning: {error}");
            Ok(())
        }
        result => result,
    }
}

/// Opens Hull's data as `hull -p` does in the current folder.
///
/// # Errors
/// Returns an error when the data directory, Store, or Runtime cannot be opened.
pub async fn open_runtime(data_dir: &Path) -> Result<(Runtime, ProjectId), CliError> {
    let prompt = CliCommand::Pipe {
        prompt: None,
        output_format: PipeOutputFormat::Text,
        verbose: false,
    };
    let (runtime, project) = open_command_runtime(data_dir, &prompt).await?;
    Ok((runtime, require_project(project)?))
}

async fn open_project_host(data_dir: &Path, project: ProjectId) -> Result<Runtime, CliError> {
    #[cfg(windows)]
    let (shell, inherited) = hull_runtime::startup_shell_inputs();
    #[cfg(unix)]
    let (shell, inherited) = {
        let inherited: Vec<_> = env::vars_os().collect();
        let shell = inherited
            .iter()
            .find(|(key, _)| key == "SHELL")
            .map(|(_, value)| PathBuf::from(value));
        (shell, inherited)
    };
    let shell = shell.ok_or_else(|| CliError("Login shell environment is unavailable.".into()))?;
    let shell_environment = hull_runtime::capture_login_shell_environment(
        &shell,
        inherited,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .map_err(|_| CliError("Login shell environment is unavailable.".into()))?;
    let runtime = match hull_runtime::open_host_runtime(data_dir, project, shell_environment).await
    {
        Ok(opened) => opened.runtime,
        Err(hull_runtime::OpenHostRuntimeError::CoordinatorBusy { direct: true, .. }) => {
            return Err(CliError(STORE_COORDINATOR_BUSY_MESSAGE.to_owned()));
        }
        Err(error) => return Err(CliError(format!("open Hull Runtime: {error}"))),
    };
    if let Err(_error) = runtime.ensure_default_project_lead(project).await {
        eprintln!("Lead team management is unavailable. Ordinary project work can continue.");
    }
    Ok(runtime)
}

/// Runs file work on the data directory off the async threads.
pub(super) async fn with_data_dir<T: Send + 'static>(
    data_dir: &Path,
    work: fn(&Path) -> Result<T, CliError>,
) -> Result<T, CliError> {
    let data_dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || work(&data_dir))
        .await
        .map_err(|_| CliError("read workspace identity: blocking worker failed".into()))?
}

/// The project an earlier prompt started, if any.
pub(super) fn saved_project_id(data_dir: &Path) -> Result<Option<ProjectId>, CliError> {
    match fs::read_to_string(data_dir.join("project-id")) {
        Ok(value) => parse_project_id(&value).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CliError(format!("read workspace identity: {error}"))),
    }
}

pub(super) fn load_or_create_project_id(data_dir: &Path) -> Result<ProjectId, CliError> {
    if let Some(project) = saved_project_id(data_dir)? {
        return Ok(project);
    }
    let path = data_dir.join("project-id");
    let project = ProjectId::new();
    let temporary_path = data_dir.join(format!(".project-id-{}.tmp", project.as_uuid()));
    let create_result = fs::write(&temporary_path, project.as_uuid().to_string())
        .and_then(|()| fs::hard_link(&temporary_path, &path));
    if let Err(error) = fs::remove_file(&temporary_path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %temporary_path.display(), "could not remove temporary workspace identity");
    }
    match create_result {
        Ok(()) => Ok(project),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let value = fs::read_to_string(&path)
                .map_err(|error| CliError(format!("read workspace identity: {error}")))?;
            parse_project_id(&value)
        }
        Err(error) => Err(CliError(format!("write workspace identity: {error}"))),
    }
}

fn parse_project_id(value: &str) -> Result<ProjectId, CliError> {
    uuid::Uuid::parse_str(value.trim())
        .map(ProjectId::from_uuid)
        .map_err(|_| CliError("saved workspace identity is invalid".into()))
}
