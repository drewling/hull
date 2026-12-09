use super::{CliError, ProjectId, Runtime, STORE_COORDINATOR_BUSY_MESSAGE};
use std::{
    env, fs,
    io::{self, Write as _},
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

pub(super) fn data_directory_creation_error() -> CliError {
    CliError(
        "Hull could not create its data folder, so set HULL_DATA_DIR to a writable folder.".into(),
    )
}

/// Opens the app-compatible Store and Runtime for one CLI process.
///
/// # Errors
/// Returns an error when the data directory, Store, or Runtime cannot be opened.
pub async fn open_runtime(data_dir: &Path) -> Result<(Runtime, ProjectId), CliError> {
    Box::pin(open_runtime_inner(data_dir)).await
}

async fn open_runtime_inner(data_dir: &Path) -> Result<(Runtime, ProjectId), CliError> {
    let runtime_data_dir = data_dir.to_path_buf();
    let setup_data_dir = runtime_data_dir.clone();
    // Dropping this future does not stop an already-started blocking task. Workspace setup may
    // therefore finish in the background; Store acquisition remains the subsequent coordinator-gated step.
    let (project, launch_root, _startup_data_root_guard) = tokio::task::spawn_blocking(move || {
        let data_root_guard = hull_runtime::prepare_data_root(&setup_data_dir)
            .map_err(|_| data_directory_creation_error())?;
        let project = load_or_create_project_id(&setup_data_dir)?;
        let launch_root = env::current_dir()
            .map_err(|error| CliError(format!("read current directory: {error}")))?;
        Ok::<_, CliError>((project, launch_root, data_root_guard))
    })
    .await
    .map_err(|_| CliError("initialize CLI workspace: blocking worker failed".into()))??;
    let (shell, inherited) = hull_runtime::startup_shell_inputs();
    let shell = shell.ok_or_else(|| CliError("Login shell environment is unavailable.".into()))?;
    let shell_environment = hull_runtime::capture_login_shell_environment(
        &shell,
        inherited,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .map_err(|_| CliError("Login shell environment is unavailable.".into()))?;
    let opened = match hull_runtime::open_host_runtime(
        &runtime_data_dir,
        project,
        &launch_root,
        shell_environment,
    )
    .await
    {
        Ok(opened) => opened,
        Err(hull_runtime::OpenHostRuntimeError::CoordinatorBusy { direct: true, .. }) => {
            return Err(CliError(STORE_COORDINATOR_BUSY_MESSAGE.to_owned()));
        }
        Err(error) => return Err(CliError(format!("open Hull Runtime: {error}"))),
    };
    if let Some(backup) = &opened.data_reset {
        eprintln!("Hull started with fresh data. Old data is kept in the data folder as {backup}.");
    }
    let runtime = opened.runtime;
    let project = runtime
        .ensure_workspace_project(project, "My workspace", launch_root)
        .await?;
    if let Err(_error) = runtime.ensure_default_project_lead(project).await {
        eprintln!("Lead team management is unavailable. Ordinary project work can continue.");
    }
    Ok((runtime, project))
}

pub(super) fn load_or_create_project_id(data_dir: &Path) -> Result<ProjectId, CliError> {
    let path = data_dir.join("project-id");
    match fs::read_to_string(&path) {
        Ok(value) => parse_project_id(&value),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let project = ProjectId::new();
            // Publish only a complete identity and keep the winner of concurrent first launches.
            let create_result = (|| -> io::Result<()> {
                let mut temporary = tempfile::NamedTempFile::new_in(data_dir)?;
                write!(temporary, "{}", project.as_uuid())?;
                temporary
                    .into_temp_path()
                    .persist_noclobber(&path)
                    .map_err(|error| error.error)
            })();
            match create_result {
                Ok(()) => Ok(project),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let value = fs::read_to_string(&path)
                        .map_err(|error| CliError(format!("read workspace identity: {error}")))?;
                    parse_project_id(&value)
                }
                Err(error) => Err(CliError(format!("write workspace identity: {error}"))),
            }
        }
        Err(error) => Err(CliError(format!("read workspace identity: {error}"))),
    }
}

fn parse_project_id(value: &str) -> Result<ProjectId, CliError> {
    uuid::Uuid::parse_str(value.trim())
        .map(ProjectId::from_uuid)
        .map_err(|_| CliError("saved workspace identity is invalid".into()))
}
