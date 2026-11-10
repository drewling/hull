use std::{
    collections::HashSet,
    env,
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const ALLOWED_CREDENTIALS: [&str; 3] = ["OPENROUTER_API_KEY", "EXA_API_KEY", "TAVILY_API_KEY"];

// ponytail: copy of hull-cli's startup_env, which the app cannot depend on; the app copy goes
// when the release build stops loading dotenv (audit P1-08).
#[derive(Debug, thiserror::Error)]
pub enum StartupEnvError {
    #[error("HULL_REPO_ROOT does not point to the Hull repository")]
    InvalidRepositoryRoot,
    #[error("could not open .env: {0}")]
    File(#[source] std::io::Error),
    #[error("could not parse .env: {0}")]
    Parse(#[source] dotenvy::Error),
}

/// Loads only supported development credentials from the Hull repository's `.env` file.
///
/// Inherited values always win.
///
/// # Safety
///
/// Call before starting worker threads or allowing concurrent process environment access.
///
/// # Errors
///
/// Returns an error if `HULL_REPO_ROOT` is set to a path that is not the Hull repository, or if
/// the repository's `.env` file cannot be read or parsed. A missing `.env` file is not an error.
pub unsafe fn load_startup_dotenv() -> Result<(), StartupEnvError> {
    let Some(repo_root) = repository_root()? else {
        return Ok(());
    };
    // SAFETY: The caller guarantees this startup-only function runs before threads can access env.
    unsafe { load_startup_dotenv_from(&repo_root) }
}

fn repository_root() -> Result<Option<PathBuf>, StartupEnvError> {
    if let Some(root) = env::var_os("HULL_REPO_ROOT") {
        let root = PathBuf::from(root);
        return (root.is_absolute() && is_hull_repository(&root))
            .then_some(root)
            .ok_or(StartupEnvError::InvalidRepositoryRoot)
            .map(Some);
    }

    let executable = env::current_exe().ok();
    Ok(repository_root_from_paths(
        executable.as_deref(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ))
}

fn repository_root_from_paths(executable: Option<&Path>, manifest_dir: &Path) -> Option<PathBuf> {
    let executable_root = executable
        .and_then(|executable| executable.canonicalize().ok())
        .and_then(|executable| executable.parent().and_then(find_hull_repository));
    executable_root.or_else(|| find_hull_repository(manifest_dir))
}

fn find_hull_repository(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|candidate| is_hull_repository(candidate))
        .map(Path::to_path_buf)
}

fn is_hull_repository(path: &Path) -> bool {
    path.join("Cargo.toml").is_file() && path.join("crates/runtime/Cargo.toml").is_file()
}

unsafe fn load_startup_dotenv_from(repo_root: &Path) -> Result<(), StartupEnvError> {
    let inherited = ALLOWED_CREDENTIALS
        .iter()
        .filter(|key| env::var_os(key).is_some())
        .copied()
        .collect::<HashSet<_>>();
    for (key, value) in read_allowed_values(repo_root, &inherited)? {
        // This loader is called by both entry points before either starts worker threads.
        unsafe { env::set_var(key, value) };
    }
    Ok(())
}

fn read_allowed_values(
    repo_root: &Path,
    inherited: &HashSet<&str>,
) -> Result<Vec<(String, String)>, StartupEnvError> {
    let path = repo_root.join(".env");
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(StartupEnvError::File(error));
        }
    };
    let entries = dotenvy::from_read_iter(file)
        .collect::<Result<Vec<_>, _>>()
        .map_err(StartupEnvError::Parse)?;
    Ok(allowed_values(entries, inherited))
}

fn allowed_values(
    entries: impl IntoIterator<Item = (String, String)>,
    inherited: &HashSet<&str>,
) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|(key, _)| {
            ALLOWED_CREDENTIALS.contains(&key.as_str())
                && !inherited.contains(key.as_str())
                && seen.insert(key.clone())
        })
        .collect()
}
