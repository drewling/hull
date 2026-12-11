//! A seat's own Git worktree (GOAL 19), for seats that work apart from the shared checkout.
//! Git does the work and its own checks protect the user's files: `worktree add` never touches
//! the user's checkout, `worktree remove` refuses uncommitted files and `branch -d` refuses
//! unmerged commits.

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
    /// Its own Git worktree and branch.
    Worktree,
}

pub(crate) struct Git<'a> {
    pub(crate) environment: &'a [(OsString, OsString)],
    pub(crate) context: &'a RunContext,
}

impl Git<'_> {
    /// Creates a worktree and branch for a seat from the project's current commit, under
    /// `worktrees/<project>/` in Hull's data folder. Returns the folder matching the project root
    /// inside it and the branch, or `None` when the project folder is not in a Git repository.
    pub(crate) async fn create_worktree(
        &self,
        project_root: &Path,
        data_dir: &Path,
        (project, seat, name): (ProjectId, SeatId, &str),
        cancellation: &CancellationToken,
    ) -> Result<Option<(PathBuf, String)>, String> {
        let prefix = match self
            .run(project_root, &["rev-parse", "--show-prefix"], cancellation)
            .await
        {
            Ok(prefix) => prefix,
            Err(error) if error.contains("not a git repository") => return Ok(None),
            Err(error) => return Err(error),
        };
        let slug = branch_slug(name, seat);
        let branch = format!("hull/{slug}");
        let worktree = data_dir
            .join("worktrees")
            .join(project.to_string())
            .join(&slug);
        let mut arguments = vec![OsString::from("worktree"), "add".into(), "-b".into()];
        arguments.extend([(&branch).into(), worktree.clone().into(), "HEAD".into()]);
        self.run(project_root, &arguments, cancellation).await?;
        let checkout = worktree.join(prefix);
        match tokio::fs::canonicalize(&checkout).await {
            Ok(checkout) => Ok(Some((checkout, branch))),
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

    /// Removes a seat's worktree and its branch only when Git finds nothing to lose, and says
    /// what it kept.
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
        // A switched branch belongs to its owner. A detached HEAD may be the only
        // reference to the seat's commits. Leave both worktrees available for handoff.
        let branch = current_branch(&worktree).await;
        let expected = worktree.file_name().and_then(|name| name.to_str());
        let Some(branch) = branch.filter(|branch| {
            branch
                .strip_prefix("hull/")
                .is_some_and(|name| Some(name) == expected)
        }) else {
            return format!(
                "Its worktree at {} was kept because its original branch is no longer checked out.",
                worktree.display()
            );
        };
        let remove = [
            OsString::from("worktree"),
            "remove".into(),
            worktree.clone().into(),
        ];
        if let Err(error) = self.run(project_root, &remove, cancellation).await {
            return format!("Its worktree at {} was kept: {error}", worktree.display());
        }
        // Git's branch -d can use the branch's upstream instead of the project HEAD.
        if self
            .run(
                project_root,
                &["merge-base", "--is-ancestor", &branch, "HEAD"],
                cancellation,
            )
            .await
            .is_err()
        {
            return format!(
                "Its worktree at {} was removed; branch {branch} was kept.",
                worktree.display()
            );
        }
        match self
            .run(project_root, &["branch", "-d", &branch], cancellation)
            .await
        {
            Ok(_) => format!(
                "Its worktree at {} and merged branch {branch} were removed.",
                worktree.display()
            ),
            Err(error) => format!(
                "Its worktree at {} was removed; branch {branch} was kept: {error}",
                worktree.display()
            ),
        }
    }

    async fn run(
        &self,
        directory: &Path,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        cancellation: &CancellationToken,
    ) -> Result<String, String> {
        let mut command = Command::new("git");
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
            self.environment.to_vec(),
            ProcessScope::Run {
                authority,
                context: self.context,
            },
        )
        .map_err(|_| "git could not start".to_owned())?;
        let output = tokio::select! {
            output = Box::into_pin(child.wait_with_output()) => output.map_err(|error| format!("git failed: {error}"))?,
            () = cancellation.cancelled() => return Err("cancelled".to_owned()),
        };
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        Err(error.trim().chars().take(300).collect())
    }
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

/// A readable, unique branch and folder name: the seat's name plus the end of its ID, so a
/// branch kept from a removed seat never blocks a new seat with the same name.
fn branch_slug(name: &str, seat: SeatId) -> String {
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

    #[test]
    fn branch_names_are_readable_and_unique_per_seat() {
        let seat = SeatId::from_uuid(uuid::Uuid::from_u128(0x1234_5678_9abc_def0));
        assert_eq!(
            branch_slug("Kit the Fixer!", seat),
            "kit-the-fixer-9abcdef0"
        );
        assert_eq!(branch_slug("日本", seat), "seat-9abcdef0");
    }
}
