//! Read-only Git projections for project file viewers.

use crate::bounded_process::{read_limited, spawn_process_tree};
use futures_util::stream::{self, StreamExt as _};
use std::{
    collections::BTreeMap,
    io,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, SeatId};

const OUTPUT_LIMIT: usize = 1024 * 1024;
/// How much one review reads before leaving the rest for a later one.
const REVIEW_FILES: usize = 100;
const PARALLEL_DIFFS: usize = 8;
const EXCLUDES_QUERY: &[&str] = &[
    "config",
    "--includes",
    "--type=path",
    "--default",
    "",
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

/// The branch a checkout is on and how far it has got.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitCheckout {
    pub branch: String,
    /// Whether anything is uncommitted; `None` when Git's status cannot be read.
    pub uncommitted: Option<bool>,
    /// Commits on no remote. Zero when the repository has no remote to push to.
    pub unpushed: usize,
    /// Whether the branch has commits the default branch does not.
    pub ahead_of_default: bool,
}

/// A bounded unified diff for one changed text file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitFileDiff {
    pub text: String,
    pub truncated: bool,
}

/// The diffs of the first files of a changeset that fit one read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitDiffs {
    /// Each changed file with its diff, or why Git could not show it.
    pub files: Vec<(PathBuf, Result<GitFileDiff, String>)>,
    /// How many of the requested files were reached, unchanged ones included.
    pub read: usize,
}

impl Runtime {
    /// The branch of the seat's working folder. `None` for a detached checkout, a folder outside
    /// Git or a lookup Git refuses.
    pub async fn seat_git_checkout(&self, project: ProjectId, seat: SeatId) -> Option<GitCheckout> {
        let folder = self.seat_working_directory(project, seat).await.ok()?;
        checkout(&folder).await
    }

    /// Returns staged, unstaged, and untracked changes below `root` without Git locks.
    /// A folder outside a worktree has no changes.
    pub async fn git_file_changes(
        &self,
        root: PathBuf,
    ) -> Result<Vec<GitFileChange>, RuntimeError> {
        changes(&root, Path::new(".")).await
    }

    /// Returns the unified diffs from `HEAD` for changed files, each given as its project
    /// folder and its path below it, in order and as far as one read reaches.
    /// An untracked file (or an unborn worktree) is diffed against `/dev/null`.
    pub async fn git_diffs(
        &self,
        files: Vec<(PathBuf, PathBuf)>,
    ) -> Result<GitDiffs, RuntimeError> {
        git_diffs(&files).await
    }
}

async fn checkout(root: &Path) -> Option<GitCheckout> {
    let branch = git_line(root, &["branch", "--show-current"]).await?;
    if branch.is_empty() {
        return None;
    }
    let remotes = git_line(root, &["remote"]).await?;
    let unpushed = if remotes.is_empty() {
        0
    } else {
        commits(root, &["HEAD", "--not", "--remotes"])
            .await
            .unwrap_or(0)
    };
    let remote = remotes
        .lines()
        .find(|remote| *remote == "origin")
        .or_else(|| {
            (remotes.lines().count() == 1)
                .then(|| remotes.lines().next())
                .flatten()
        });
    let ahead = if let Some(remote) = remote {
        let mut ahead = None;
        for base in ["HEAD", "main", "master"] {
            let range = format!("{remote}/{base}..HEAD");
            ahead = commits(root, &[&range]).await;
            if ahead.is_some() {
                break;
            }
        }
        ahead
    } else {
        None
    };
    let status = changes(root, Path::new(".")).await;
    Some(GitCheckout {
        branch,
        uncommitted: status.ok().map(|changes| !changes.is_empty()),
        unpushed,
        ahead_of_default: ahead.is_some_and(|ahead| ahead > 0),
    })
}

async fn commits(root: &Path, range: &[&str]) -> Option<usize> {
    let args = [&["rev-list", "--count"], range].concat();
    git_line(root, &args).await?.parse().ok()
}

async fn git_line(root: &Path, args: &[&str]) -> Option<String> {
    let (bytes, _) = git(root, args, None).await.ok()?;
    Some(String::from_utf8_lossy(&bytes).trim().to_owned())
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
    // Read only the ignore path from the user's config. Other settings can run commands.
    let (bytes, truncated) = git(root, EXCLUDES_QUERY, None).await?;
    if truncated {
        return Err(invalid_status());
    }
    let path = std::str::from_utf8(&bytes)
        .map_err(|_| invalid_status())?
        .trim_suffix('\n');
    let excludes = format!("core.excludesFile={path}");
    let mut args = Vec::new();
    if !path.is_empty() {
        args.extend(["-c", &excludes]);
    }
    args.extend([
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--",
    ]);
    let (bytes, truncated) = git(root, &args, Some(target)).await?;
    if truncated {
        return Err(RuntimeError::UserFileRead(io::Error::other(
            "Too many Git changes to display",
        )));
    }
    parse_status(&bytes, Path::new(prefix.trim_suffix('\n')))
}

async fn git_diffs(files: &[(PathBuf, PathBuf)]) -> Result<GitDiffs, RuntimeError> {
    let mut statuses = BTreeMap::new();
    let mut wanted = Vec::new();
    for (root, path) in files.iter().take(REVIEW_FILES) {
        let relative = path.strip_prefix(root).map_err(|_| invalid_path())?;
        if relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(invalid_path());
        }
        if !statuses.contains_key(root) {
            statuses.insert(root, changes(root, Path::new(".")).await?);
        }
        let change = statuses[root].iter().find(|item| item.path == relative);
        wanted.push((root.clone(), path.clone(), change.cloned()));
    }
    let mut reads = stream::iter(wanted.into_iter().map(|(root, path, change)| async move {
        let change = change?;
        let diff = file_diff(&root, &change).await;
        Some((path, diff.map_err(|err| err.to_string())))
    }))
    .buffered(PARALLEL_DIFFS);
    let mut diffs = GitDiffs {
        files: Vec::new(),
        read: 0,
    };
    let mut bytes = 0;
    while bytes < OUTPUT_LIMIT
        && let Some(read) = reads.next().await
    {
        diffs.read += 1;
        if let Some((path, diff)) = read {
            bytes += diff.as_ref().map_or(0, |diff| diff.text.len());
            diffs.files.push((path, diff));
        }
    }
    Ok(diffs)
}

async fn file_diff(root: &Path, change: &GitFileChange) -> Result<GitFileDiff, RuntimeError> {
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
    let (bytes, truncated) = git(root, &args, Some(&change.path)).await?;
    let mut text = String::from_utf8_lossy_owned(bytes);
    // The viewer already names the file, so start at the first change. A binary or mode-only
    // change has none and keeps Git's header, which is all it says.
    if let Some(at) = text.find("\n@@ ") {
        text.drain(..=at);
    }
    Ok(GitFileDiff { text, truncated })
}

async fn git(
    root: &Path,
    args: &[&str],
    path: Option<&Path>,
) -> Result<(Vec<u8>, bool), RuntimeError> {
    #[cfg(unix)]
    let mut command = {
        let mut command = Command::new("git");
        command.env_clear().env("PATH", "/usr/bin:/bin");
        command
    };
    #[cfg(windows)]
    let mut command = {
        let environment = crate::project_shell_environment(std::env::vars_os());
        let path = environment
            .iter()
            .find(|(key, _)| key == "Path")
            .map(|(_, value)| value.as_os_str())
            .unwrap_or_default();
        let git = crate::bounded_process::windows_path_executable(path, "git.exe")
            .map_err(RuntimeError::UserFileRead)?;
        let mut command = Command::new(git);
        command.env_clear().envs(environment);
        command
    };
    command
        .current_dir(root)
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
        .stderr(Stdio::piped());
    // Even rev-parse expands repository-local paths starting with ~/.
    for key in ["HOME", "XDG_CONFIG_HOME"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    if args != EXCLUDES_QUERY {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        command.env("GIT_CONFIG_GLOBAL", null);
    }
    let mut child = spawn_process_tree(&mut command).map_err(RuntimeError::UserFileRead)?;
    let missing_pipe = || RuntimeError::UserFileRead(io::Error::other("Missing Git output pipe"));
    let stdout = child.stdout.take().ok_or_else(missing_pipe)?;
    let stderr = child.stderr.take().ok_or_else(missing_pipe)?;
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(
            async {
                let status = child.wait().await?;
                child.kill_tree();
                Ok(status)
            },
            read_limited(stdout, OUTPUT_LIMIT, None, CancellationToken::new()),
            read_limited(stderr, 1024, None, CancellationToken::new())
        )
    })
    .await;
    let Ok(result) = result else {
        child.terminate().await;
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

        run_git(
            repository.path(),
            ["config", "core.excludesFile", "~/hull-test-missing-ignore"],
        );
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

        let files = ["modified.txt", "clean.txt", "new.txt"]
            .map(|name| (project.clone(), project.join(name)));
        let diffs = git_diffs(&files).await.unwrap();
        assert_eq!(diffs.read, 3);
        let [(_, Ok(modified)), (_, Ok(untracked))] = &diffs.files[..] else {
            panic!("{diffs:?}");
        };
        assert!(modified.text.starts_with("@@ "), "{}", modified.text);
        assert!(modified.text.contains("-before"));
        assert!(modified.text.contains("+after"));
        assert!(untracked.text.contains("+new"));
        let outside = [(project.clone(), project.join("../other"))];
        assert!(git_diffs(&outside).await.is_err());
        // One read stops at its file limit; the caller asks again for the rest.
        let many = vec![files[0].clone(); REVIEW_FILES + 1];
        assert_eq!(git_diffs(&many).await.unwrap().read, REVIEW_FILES);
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
        let missing = [(outside.path().into(), outside.path().join("missing.txt"))];
        assert!(git_diffs(&missing).await.unwrap().files.is_empty());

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
        let diffs = git_diffs(&[(repository.path().into(), file)])
            .await
            .unwrap();
        assert!(diffs.files[0].1.as_ref().unwrap().text.contains("+first"));
    }

    #[tokio::test]
    async fn reports_the_branch_and_what_is_not_pushed_yet() {
        let repository = tempdir().unwrap();
        let commit = [
            "-c",
            "user.name=Hull",
            "-c",
            "user.email=hull@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "work",
        ];
        run_git(repository.path(), ["init", "-b", "main"]);
        run_git(repository.path(), commit);
        let state = |branch: &str, unpushed, ahead_of_default| {
            Some(GitCheckout {
                branch: branch.into(),
                uncommitted: Some(false),
                unpushed,
                ahead_of_default,
            })
        };
        // Nowhere to push.
        assert_eq!(checkout(repository.path()).await, state("main", 0, false));

        run_git(repository.path(), ["remote", "add", "origin", "."]);
        run_git(
            repository.path(),
            ["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
        run_git(repository.path(), ["checkout", "-b", "work"]);
        run_git(repository.path(), commit);
        assert_eq!(checkout(repository.path()).await, state("work", 1, true));
        run_git(
            repository.path(),
            ["remote", "rename", "origin", "upstream"],
        );
        assert_eq!(checkout(repository.path()).await, state("work", 1, true));
        run_git(
            repository.path(),
            ["update-ref", "refs/remotes/upstream/work", "HEAD"],
        );
        assert_eq!(checkout(repository.path()).await, state("work", 0, true));

        run_git(repository.path(), ["checkout", "--detach"]);
        assert_eq!(checkout(repository.path()).await, None);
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
