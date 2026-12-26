//! Read-only Git projections for project file viewers.

use crate::bounded_process::{read_limited, terminate_process_group};
use std::{
    io,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::{Runtime, RuntimeError};

const OUTPUT_LIMIT: usize = 1024 * 1024;
const EXCLUDES_QUERY: &[&str] = &[
    "config",
    "--includes",
    "--type=path",
    "--get",
    "core.excludesFile",
];

/// The working-tree state Git reports for a project file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitFileStatus {
    Added,
    Deleted,
    Modified,
    Untracked,
}

/// A changed path relative to the requested project folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitFileChange {
    pub path: PathBuf,
    pub status: GitFileStatus,
}

/// A bounded unified diff for one changed text file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitFileDiff {
    pub text: String,
    pub truncated: bool,
}

impl Runtime {
    /// Returns staged, unstaged, and untracked changes below `root` without Git locks.
    /// A folder outside a worktree has no changes.
    pub async fn git_file_changes(
        &self,
        root: PathBuf,
    ) -> Result<Vec<GitFileChange>, RuntimeError> {
        changes(&root, Path::new(".")).await
    }

    /// Returns the unified diff from `HEAD` for a changed file below `root`.
    /// An untracked file (or an unborn worktree) is diffed against `/dev/null`.
    pub async fn git_file_diff(
        &self,
        root: PathBuf,
        path: PathBuf,
    ) -> Result<Option<GitFileDiff>, RuntimeError> {
        git_file_diff(&root, &path).await
    }
}

async fn changes(root: &Path, target: &Path) -> Result<Vec<GitFileChange>, RuntimeError> {
    let prefix = match git(root, &["rev-parse", "--show-prefix"], None).await {
        Ok(output) => output.0,
        Err(RuntimeError::UserFileRead(err))
            if err.to_string().contains("not a git repository") =>
        {
            return Ok(Vec::new());
        }
        Err(err) => return Err(err),
    };
    let prefix = std::str::from_utf8(&prefix).map_err(|_| invalid_status())?;
    // Status may execute a repository's clean filter even when we only ask for filenames.
    let (keys, truncated) = git(root, &["config", "--name-only", "--null", "--list"], None).await?;
    if truncated
        || keys.split(|b| *b == 0).any(|key| {
            key.starts_with(b"filter.") && (key.ends_with(b".clean") || key.ends_with(b".process"))
        })
    {
        return Err(RuntimeError::UserFileRead(io::Error::other(
            "Cannot preview Git changes with custom filters",
        )));
    }
    let excludes = excludes_file(root).await;
    let (bytes, truncated) = git(
        root,
        &[
            "-c",
            &excludes,
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--",
        ],
        Some(target),
    )
    .await?;
    if truncated {
        return Err(RuntimeError::UserFileRead(io::Error::other(
            "Too many Git changes to display",
        )));
    }
    parse_status(&bytes, Path::new(prefix.trim_suffix('\n')))
}

/// The `core.excludesFile` that Git would use, without enabling global configuration for status.
async fn excludes_file(root: &Path) -> String {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let configured = git(root, EXCLUDES_QUERY, None)
        .await
        .ok()
        .and_then(|(bytes, _)| configured_path(&bytes));
    let path = configured.unwrap_or_else(|| {
        xdg_config_home
            .unwrap_or_else(|| home.join(".config"))
            .join("git/ignore")
            .display()
            .to_string()
    });
    format!("core.excludesFile={path}")
}

fn configured_path(bytes: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes)
        .ok()
        .map(|path| path.trim_end_matches(['\r', '\n']).to_owned())
        .filter(|path| !path.is_empty())
}

async fn git_file_diff(root: &Path, path: &Path) -> Result<Option<GitFileDiff>, RuntimeError> {
    let relative = path.strip_prefix(root).map_err(|_| invalid_path())?;
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(invalid_path());
    }
    let Some(change) = changes(root, relative)
        .await?
        .into_iter()
        .find(|item| item.path == relative)
    else {
        return Ok(None);
    };
    let mut args = vec![
        "diff",
        "--relative",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
    ];
    // Files without a committed version use the same unified format as tracked changes.
    if matches!(
        change.status,
        GitFileStatus::Untracked | GitFileStatus::Added
    ) {
        args.extend(["--no-index", "--", "/dev/null"]);
    } else {
        args.extend(["HEAD", "--"]);
    }
    let (bytes, truncated) = git(root, &args, Some(relative)).await?;
    let mut text = String::from_utf8_lossy_owned(bytes);
    // The viewer already names the file, so start at the first change. A binary or mode-only
    // change has none and keeps Git's header, which is all it says.
    if let Some(at) = text.find("\n@@ ") {
        text.drain(..=at);
    }
    Ok(Some(GitFileDiff { text, truncated }))
}

async fn git(
    root: &Path,
    args: &[&str],
    path: Option<&Path>,
) -> Result<(Vec<u8>, bool), RuntimeError> {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--no-optional-locks",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "diff.ignoreSubmodules=all",
        ])
        .args(args)
        .args(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    if args == EXCLUDES_QUERY {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        command.env("HOME", home);
        if let Some(xdg_config_home) = std::env::var_os("XDG_CONFIG_HOME") {
            command.env("XDG_CONFIG_HOME", xdg_config_home);
        }
    } else {
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    }
    let mut child = command.spawn().map_err(RuntimeError::UserFileRead)?;
    let missing_pipe = || RuntimeError::UserFileRead(io::Error::other("Missing Git output pipe"));
    let stdout = child.stdout.take().ok_or_else(missing_pipe)?;
    let stderr = child.stderr.take().ok_or_else(missing_pipe)?;
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(
            child.wait(),
            read_limited(stdout, OUTPUT_LIMIT, None, CancellationToken::new()),
            read_limited(stderr, 1024, None, CancellationToken::new())
        )
    })
    .await;
    let Ok(result) = result else {
        if let Some(id) = child.id() {
            terminate_process_group(&mut child, id).await;
        }
        return Err(RuntimeError::UserFileRead(io::Error::new(
            io::ErrorKind::TimedOut,
            "Git timed out",
        )));
    };
    let (status, output, (error, _)) = result.map_err(RuntimeError::UserFileRead)?;
    if status.success() || (args.contains(&"--no-index") && status.code() == Some(1)) {
        return Ok(output);
    }
    Err(RuntimeError::UserFileRead(io::Error::other(
        String::from_utf8_lossy(&error).trim().to_owned(),
    )))
}

fn parse_status(bytes: &[u8], prefix: &Path) -> Result<Vec<GitFileChange>, RuntimeError> {
    let mut changes = Vec::new();
    for record in bytes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let [index, worktree, b' ', name @ ..] = record else {
            return Err(invalid_status());
        };
        let status = match (*index, *worktree) {
            (b'?', b'?') => GitFileStatus::Untracked,
            (b'D', _) | (_, b'D') => GitFileStatus::Deleted,
            (b'A', _) | (_, b'A') => GitFileStatus::Added,
            _ => GitFileStatus::Modified,
        };
        let name = std::str::from_utf8(name).map_err(|_| invalid_status())?;
        let path = Path::new(name)
            .strip_prefix(prefix)
            .map_err(|_| invalid_status())?;
        if path.as_os_str().is_empty()
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(invalid_status());
        }
        changes.push(GitFileChange {
            path: path.to_owned(),
            status,
        });
    }
    Ok(changes)
}

fn invalid_status() -> RuntimeError {
    RuntimeError::UserFileRead(io::Error::new(
        io::ErrorKind::InvalidData,
        "Git returned an invalid file status",
    ))
}

fn invalid_path() -> RuntimeError {
    RuntimeError::UserFileRead(io::Error::new(
        io::ErrorKind::InvalidInput,
        "file is outside the project folder",
    ))
}

#[cfg(test)]
mod tests {
    use std::{fs, process::Command};

    use tempfile::tempdir;

    use super::*;

    #[tokio::test]
    async fn reads_changes_and_diffs_from_a_real_subdirectory_worktree() {
        let repository = tempdir().unwrap();
        run_git(repository.path(), ["init"]);
        let project = repository.path().join("project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("modified.txt"), "before\n").unwrap();
        fs::write(project.join("deleted.txt"), "gone\n").unwrap();
        run_git(repository.path(), ["add", "."]);
        run_git(
            repository.path(),
            [
                "-c",
                "user.name=Hull",
                "-c",
                "user.email=hull@example.test",
                "commit",
                "-m",
                "initial",
            ],
        );
        fs::write(project.join("modified.txt"), "after\n").unwrap();
        fs::remove_file(project.join("deleted.txt")).unwrap();
        fs::write(project.join("new.txt"), "new\n").unwrap();
        fs::write(project.join("added.txt"), "added\n").unwrap();
        run_git(repository.path(), ["add", "project/added.txt"]);

        let entries = changes(&project, Path::new(".")).await.unwrap();
        for (path, status) in [
            ("modified.txt", GitFileStatus::Modified),
            ("deleted.txt", GitFileStatus::Deleted),
            ("added.txt", GitFileStatus::Added),
            ("new.txt", GitFileStatus::Untracked),
        ] {
            let change = GitFileChange {
                path: path.into(),
                status,
            };
            assert!(entries.contains(&change), "{path}");
        }

        let modified = git_file_diff(&project, &project.join("modified.txt"))
            .await
            .unwrap()
            .unwrap();
        assert!(modified.text.starts_with("@@ "), "{}", modified.text);
        assert!(modified.text.contains("-before"));
        assert!(modified.text.contains("+after"));
        let untracked = git_file_diff(&project, &project.join("new.txt"))
            .await
            .unwrap()
            .unwrap();
        assert!(untracked.text.contains("+new"));
        assert!(
            git_file_diff(&project, &project.join("../other"))
                .await
                .is_err()
        );
        run_git(repository.path(), ["config", "filter.example.clean", "cat"]);
        assert!(changes(&project, Path::new(".")).await.is_err());
    }

    #[tokio::test]
    async fn returns_no_projection_outside_a_worktree_and_diffs_an_unborn_worktree() {
        let outside = tempdir().unwrap();
        assert!(
            changes(outside.path(), Path::new("."))
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            git_file_diff(outside.path(), &outside.path().join("missing.txt"))
                .await
                .unwrap()
                .is_none()
        );

        let repository = tempdir().unwrap();
        run_git(repository.path(), ["init"]);
        let file = repository.path().join("first.txt");
        fs::write(&file, "first\n").unwrap();
        assert_eq!(
            changes(repository.path(), Path::new(".")).await.unwrap(),
            vec![GitFileChange {
                path: "first.txt".into(),
                status: GitFileStatus::Untracked,
            }]
        );
        run_git(repository.path(), ["add", "first.txt"]);
        let diff = git_file_diff(repository.path(), &file)
            .await
            .unwrap()
            .unwrap();
        assert!(diff.text.contains("+first"));
    }

    fn run_git<const N: usize>(root: &Path, arguments: [&str; N]) {
        assert!(
            Command::new("git")
                .current_dir(root)
                .args(arguments)
                .status()
                .unwrap()
                .success()
        );
    }
}
