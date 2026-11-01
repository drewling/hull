use std::{
    collections::HashSet,
    env,
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const ALLOWED_CREDENTIALS: [&str; 3] = ["OPENROUTER_API_KEY", "EXA_API_KEY", "TAVILY_API_KEY"];

#[derive(Debug, thiserror::Error)]
pub enum StartupEnvError {
    #[error("HULL_REPO_ROOT does not point to the Hull repository")]
    InvalidRepositoryRoot,
    #[error("could not open .env: {0}")]
    File(#[source] std::io::Error),
    #[error("could not parse .env: {0}")]
    Parse(#[source] dotenvy::Error),
}

/// Loads only supported development credentials from `cwd/.env`.
///
/// Inherited values always win.
///
/// # Safety
///
/// Call before starting worker threads or allowing concurrent process environment access.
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

    let executable_root = env::current_exe()
        .ok()
        .and_then(|executable| executable.canonicalize().ok())
        .and_then(|executable| executable.parent().and_then(find_hull_repository));
    Ok(executable_root)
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
    cwd: &Path,
    inherited: &HashSet<&str>,
) -> Result<Vec<(String, String)>, StartupEnvError> {
    let path = cwd.join(".env");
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_only_allowlisted_credentials_and_preserves_inherited_values() {
        let contents = concat!(
            "OPENROUTER_API_KEY=from-file\n",
            "OPENROUTER_API_KEY=duplicate-must-not-win\n",
            "EXA_API_KEY=\"quoted value\"\n",
            "EXA_API_KEY=duplicate-must-not-win\n",
            "TAVILY_API_KEY=also-from-file\n",
            "UNRELATED_SECRET=must-not-load\n",
        );
        let entries = dotenvy::from_read_iter(Cursor::new(contents))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let inherited = HashSet::from(["OPENROUTER_API_KEY"]);

        assert_eq!(
            allowed_values(entries, &inherited),
            [
                ("EXA_API_KEY".into(), "quoted value".into()),
                ("TAVILY_API_KEY".into(), "also-from-file".into()),
            ]
        );
    }

    #[test]
    fn reads_only_the_working_directory_dotenv_file() {
        let root = tempfile::tempdir().unwrap();
        let working_directory = root.path().join("project");
        std::fs::create_dir(&working_directory).unwrap();
        std::fs::write(root.path().join(".env"), "EXA_API_KEY=parent\n").unwrap();
        let inherited = HashSet::new();

        assert!(
            read_allowed_values(&working_directory, &inherited)
                .unwrap()
                .is_empty()
        );

        std::fs::write(working_directory.join(".env"), "EXA_API_KEY=project\n").unwrap();
        assert_eq!(
            read_allowed_values(&working_directory, &inherited).unwrap(),
            [("EXA_API_KEY".into(), "project".into())]
        );
    }

    #[test]
    fn finds_repository_dotenv_from_executable_when_launch_cwd_differs() {
        let root = tempfile::tempdir().unwrap();
        let repository = root.path().join("repo");
        let executable_directory = repository.join("target/debug");
        let launch_directory = root.path().join("elsewhere");
        std::fs::create_dir_all(repository.join("crates/runtime")).unwrap();
        std::fs::create_dir_all(&executable_directory).unwrap();
        std::fs::create_dir(&launch_directory).unwrap();
        std::fs::write(repository.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(
            repository.join("crates/runtime/Cargo.toml"),
            "[package]\nname = \"hull-runtime\"\n",
        )
        .unwrap();

        assert_eq!(
            find_hull_repository(&executable_directory),
            Some(repository.clone())
        );
        assert_eq!(find_hull_repository(&launch_directory), None);
    }
}
