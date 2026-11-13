use super::{CliError, ProjectId, Runtime, STORE_COORDINATOR_BUSY_MESSAGE};
use hull_core::CommandId;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Resolves the same per-user data directory used by the app host.
///
/// # Errors
/// Returns an error when the home directory cannot be resolved.
pub fn default_data_dir() -> Result<PathBuf, CliError> {
    let home = env::var_os("HOME").ok_or_else(|| CliError("HOME is not set".into()))?;
    Ok(PathBuf::from(home).join("Library/Application Support/Hull"))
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
    Box::pin(open_runtime_inner(
        data_dir,
        Some(STORE_COORDINATOR_BUSY_MESSAGE),
    ))
    .await
}

/// Opens the app-compatible Runtime for a work-create command and explains coordinator contention.
///
/// # Errors
/// Returns an error when the data directory, Store, or Runtime cannot be opened. If the app
/// already owns the Store, reports that work was not started and should be started from the app.
pub async fn open_runtime_for_work_create(
    data_dir: &Path,
) -> Result<(Runtime, ProjectId), CliError> {
    Box::pin(open_runtime_inner(
        data_dir,
        Some("work not started: the app holds this project; start it from the app"),
    ))
    .await
}

async fn open_runtime_inner(
    data_dir: &Path,
    coordinator_busy_message: Option<&str>,
) -> Result<(Runtime, ProjectId), CliError> {
    let runtime_data_dir = data_dir.to_path_buf();
    let setup_data_dir = runtime_data_dir.clone();
    // Dropping this future does not stop an already-started blocking task. Workspace setup may
    // therefore finish in the background; Store acquisition remains the subsequent coordinator-gated step.
    let (project, launch_root) = tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&setup_data_dir).map_err(|_| data_directory_creation_error())?;
        let project = load_or_create_project_id(&setup_data_dir)?;
        let launch_root = env::current_dir()
            .map_err(|error| CliError(format!("read current directory: {error}")))?;
        Ok::<_, CliError>((project, launch_root))
    })
    .await
    .map_err(|_| CliError("initialize CLI workspace: blocking worker failed".into()))??;
    let inherited: Vec<_> = env::vars_os().collect();
    let shell = inherited
        .iter()
        .find(|(key, _)| key == "SHELL")
        .map(|(_, value)| PathBuf::from(value))
        .ok_or_else(|| CliError("Login shell environment is unavailable.".into()))?;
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
        Err(hull_runtime::OpenHostRuntimeError::Store(
            hull_runtime::StoreError::CoordinatorAlreadyRunning,
        )) if let Some(message) = coordinator_busy_message => {
            return Err(CliError(message.to_owned()));
        }
        Err(error) => return Err(CliError(format!("open Hull Runtime: {error}"))),
    };
    if let Some(backup) = &opened.data_reset {
        eprintln!("Hull started with fresh data. Old data is kept in the data folder as {backup}.");
    }
    let runtime = opened.runtime;
    let project = ensure_project_for_root(&runtime, project, "My workspace", launch_root).await?;
    if let Err(_error) = runtime.ensure_default_project_lead(project).await {
        eprintln!("Lead team management is unavailable. Ordinary project work can continue.");
    }
    Ok((runtime, project))
}

pub(super) async fn ensure_project_for_root(
    runtime: &Runtime,
    project: ProjectId,
    name: &str,
    root: PathBuf,
) -> Result<ProjectId, hull_runtime::RuntimeError> {
    match runtime.project_roster(project, 1).await {
        Ok(_) => Ok(project),
        Err(hull_runtime::RuntimeError::Store(hull_runtime::StoreError::ProjectNotFound)) => Ok(
            match runtime
                .create_project(CommandId::new(), project, name.to_owned(), root)
                .await?
            {
                hull_core::ProjectCreationOutcome::Created(project)
                | hull_core::ProjectCreationOutcome::AlreadyExists(project) => project,
            },
        ),
        Err(error) => Err(error),
    }
}

pub(super) fn load_or_create_project_id(data_dir: &Path) -> Result<ProjectId, CliError> {
    let path = data_dir.join("project-id");
    match fs::read_to_string(&path) {
        Ok(value) => parse_project_id(&value),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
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
        Err(error) => Err(CliError(format!("read workspace identity: {error}"))),
    }
}

fn parse_project_id(value: &str) -> Result<ProjectId, CliError> {
    uuid::Uuid::parse_str(value.trim())
        .map(ProjectId::from_uuid)
        .map_err(|_| CliError("saved workspace identity is invalid".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_runtime::{ShutdownMode, Store};

    #[tokio::test]
    async fn existing_root_reuses_the_persisted_project_identity() {
        let data = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let existing = ProjectId::new();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        assert_eq!(
            store
                .create_project(CommandId::new(), existing, "Existing", &root)
                .unwrap(),
            hull_core::ProjectCreationOutcome::Created(existing)
        );
        let runtime =
            Runtime::new(store, data.path().join("artifacts"), Vec::new(), Vec::new()).unwrap();

        let selected = ensure_project_for_root(&runtime, ProjectId::new(), "Requested", root)
            .await
            .unwrap();
        assert_eq!(selected, existing);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
