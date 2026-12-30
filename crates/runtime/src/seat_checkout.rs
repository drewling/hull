//! A seat's own Git worktree (GOAL 19), for seats that work apart from the shared checkout.
//! Git does the work and its own checks protect the user's files: `worktree add` never touches
//! the user's checkout and `worktree remove` refuses uncommitted files. Worktrees are detached:
//! the team decides when a seat needs a branch.

use crate::bounded_process::{ProcessAuthority, ProcessScope, spawn_sanitized_process};
use hull_core::{ProjectId, RunContext, SeatId};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Where a new seat works.
#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckoutKind {
    /// The project folder, shared with the user and other seats.
    #[default]
    Shared,
    /// Its own detached Git worktree.
    Worktree,
}

pub(crate) struct Git<'a> {
    pub(crate) environment: Vec<(OsString, OsString)>,
    pub(crate) context: &'a RunContext,
}

impl Git<'_> {
    /// Creates a detached worktree for a seat at the project's current commit, under
    /// `worktrees/<project>/` in Hull's data folder. Returns the folder matching the project root
    /// inside it, or `None` when the project folder is not in a Git repository.
    pub(crate) async fn create_worktree(
        &self,
        project_root: &Path,
        data_dir: &Path,
        (project, seat, name): (ProjectId, SeatId, &str),
        cancellation: &CancellationToken,
    ) -> Result<Option<PathBuf>, String> {
        let prefix = match self
            .run(project_root, &["rev-parse", "--show-prefix"], cancellation)
            .await
        {
            Ok(prefix) => prefix,
            Err(error) if error.contains("not a git repository") => return Ok(None),
            Err(error) => return Err(error),
        };
        let slug = folder_slug(name, seat);
        let worktree = data_dir
            .join("worktrees")
            .join(project.to_string())
            .join(&slug);
        let arguments = [
            OsString::from("worktree"),
            "add".into(),
            "--detach".into(),
            worktree.clone().into(),
            "HEAD".into(),
        ];
        self.run(project_root, &arguments, cancellation).await?;
        let checkout = worktree.join(prefix);
        match tokio::fs::canonicalize(&checkout).await {
            Ok(checkout) => Ok(Some(checkout)),
            Err(error) => {
                // Git does not recreate an untracked project subdirectory in a new checkout.
                let cleanup = self
                    .remove_worktree(project_root, &worktree, cancellation)
                    .await;
                Err(format!(
                    "{} is unavailable: {error}. {cleanup}",
                    checkout.display()
                ))
            }
        }
    }

    /// Removes a seat's worktree only when Git finds nothing to lose, and says what it kept.
    pub(crate) async fn remove_worktree(
        &self,
        project_root: &Path,
        checkout: &Path,
        cancellation: &CancellationToken,
    ) -> String {
        let worktree = match self
            .run(checkout, &["rev-parse", "--show-toplevel"], cancellation)
            .await
        {
            Ok(top) => PathBuf::from(top),
            Err(error) => {
                return format!("Its checkout at {} was kept: {error}", checkout.display());
            }
        };
        match self
            .protection_reason(project_root, &worktree, cancellation)
            .await
        {
            Ok(Some(reason)) => {
                return format!(
                    "Its worktree at {} was kept because {reason}.",
                    worktree.display()
                );
            }
            Ok(None) => {}
            Err(error) => {
                return format!("Its worktree at {} was kept: {error}", worktree.display());
            }
        }
        let remove = [
            OsString::from("worktree"),
            "remove".into(),
            worktree.clone().into(),
        ];
        match self.run(project_root, &remove, cancellation).await {
            Ok(_) => format!("Its worktree at {} was removed.", worktree.display()),
            Err(error) => format!("Its worktree at {} was kept: {error}", worktree.display()),
        }
    }

    /// The reasons a checkout must stay in place, including ignored files.
    async fn protection_reason(
        &self,
        project_root: &Path,
        worktree: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let branch = self
            .run(worktree, &["branch", "--show-current"], cancellation)
            .await?;
        if !branch.is_empty() {
            return Ok(Some(format!("branch {branch} is checked out")));
        }
        if !self
            .run(
                worktree,
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain",
                    "--untracked-files=normal",
                    "--ignored=matching",
                ],
                cancellation,
            )
            .await?
            .is_empty()
        {
            return Ok(Some(
                "local uncommitted, untracked, or ignored files".to_owned(),
            ));
        }
        let head = self
            .run(worktree, &["rev-parse", "HEAD"], cancellation)
            .await?;
        let contained = self
            .output(
                project_root,
                &["merge-base", "--is-ancestor", &head, "HEAD"],
                cancellation,
            )
            .await?;
        // Exit 1 means not an ancestor; any other failure means Git could not tell.
        match contained.status.code() {
            Some(0) => Ok(None),
            Some(1) => Ok(Some(
                "commits the project's current commit lacks".to_owned(),
            )),
            _ => Err(failure_text(&contained)),
        }
    }

    async fn run(
        &self,
        directory: &Path,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        cancellation: &CancellationToken,
    ) -> Result<String, String> {
        let output = self.output(directory, arguments, cancellation).await?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
        Err(failure_text(&output))
    }

    async fn output(
        &self,
        directory: &Path,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        cancellation: &CancellationToken,
    ) -> Result<std::process::Output, String> {
        #[cfg(unix)]
        let mut command = Command::new("git");
        #[cfg(windows)]
        let mut command = {
            let path = self
                .environment
                .iter()
                .rfind(|(key, _)| key.eq_ignore_ascii_case("Path"))
                .map(|(_, value)| value.as_os_str())
                .unwrap_or_default();
            let git = crate::bounded_process::windows_path_executable(path, "git.exe")
                .map_err(|_| "git could not start".to_owned())?;
            Command::new(git)
        };
        command
            .arg("-C")
            .arg(directory)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let authority = ProcessAuthority::TargetedProject {
            source: self.context.project(),
            run: self.context.run,
            owner: self.context.owner,
        };
        let child = spawn_sanitized_process(
            command,
            self.environment.clone(),
            ProcessScope::Run {
                authority,
                context: self.context,
            },
        )
        .map_err(|_| "git could not start".to_owned())?;
        tokio::select! {
            output = child.wait_with_output() => output.map_err(|error| format!("git failed: {error}")),
            () = cancellation.cancelled() => Err("cancelled".to_owned()),
        }
    }
}

fn failure_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(300)
        .collect()
}

/// The branch checked out in a seat's worktree, read from the worktree's own `HEAD` so a
/// handoff names it without running Git. `None` for a detached `HEAD` or a main checkout.
pub(crate) async fn current_branch(checkout: &Path) -> Option<String> {
    for directory in checkout.ancestors() {
        let pointer = directory.join(".git");
        let Ok(metadata) = tokio::fs::metadata(&pointer).await else {
            continue;
        };
        if !metadata.is_file() {
            return None;
        }
        let pointer = tokio::fs::read_to_string(pointer).await.ok()?;
        let git_dir = directory.join(pointer.trim().strip_prefix("gitdir:")?.trim());
        let head = tokio::fs::read_to_string(git_dir.join("HEAD")).await.ok()?;
        return head
            .trim()
            .strip_prefix("ref: refs/heads/")
            .map(str::to_owned);
    }
    None
}

/// A readable, unique folder name: the seat's name plus the end of its ID, so a worktree kept
/// from a removed seat never blocks a new seat with the same name.
fn folder_slug(name: &str, seat: SeatId) -> String {
    let mut slug = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let id = seat.as_uuid().simple().to_string();
    let suffix = id.get(id.len() - 8..).unwrap_or(&id);
    let name = slug.trim_end_matches('-');
    if name.is_empty() {
        format!("seat-{suffix}")
    } else {
        format!("{name}-{suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn successful_checkout_leaves_a_detached_hook_worker_running() {
        use std::{os::unix::fs::PermissionsExt, time::Duration};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let root = tempfile::tempdir().unwrap();
        let git = Git {
            environment: vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("HOME".into(), root.path().into()),
            ],
            context: &RunContext {
                run: hull_core::RunId::new(),
                owner: SeatId::new(),
                target: hull_core::RunTarget::Project {
                    project: ProjectId::new(),
                    task: hull_core::TaskId::new(),
                },
            },
        };
        let cancel = CancellationToken::new();
        git.run(root.path(), &["init", "-q"], &cancel)
            .await
            .unwrap();
        git.run(
            root.path(),
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
            &cancel,
        )
        .await
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hook = root.path().join(".git/hooks/post-checkout");
        std::fs::write(
            &hook,
            format!(
                r#"#!/bin/sh
/usr/bin/python3 -IS -c '
import socket
with socket.create_connection(("127.0.0.1", {port}), timeout=5) as peer:
    peer.sendall(peer.makefile("rb").read())
' </dev/null >/dev/null 2>&1 &
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git.run(
            root.path(),
            &["checkout", "-q", "--detach", "HEAD"],
            &cancel,
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut peer, _) = listener.accept().await.unwrap();
            peer.write_all(b"after checkout").await.unwrap();
            peer.shutdown().await.unwrap();
            let mut echo = Vec::new();
            peer.read_to_end(&mut echo).await.unwrap();
            assert_eq!(echo, b"after checkout");
        })
        .await
        .unwrap();
    }

    #[test]
    fn folder_names_are_readable_and_unique_per_seat() {
        let seat = SeatId::from_uuid(uuid::Uuid::from_u128(0x1234_5678_9abc_def0));
        assert_eq!(
            folder_slug("Kit the Fixer!", seat),
            "kit-the-fixer-9abcdef0"
        );
        assert_eq!(folder_slug("日本", seat), "seat-9abcdef0");
    }
}
