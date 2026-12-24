//! Read-only lookup of the GitHub pull request for a seat's checkout, through the user's `gh`.

use crate::Runtime;
use crate::bounded_process::{read_limited, terminate_process_group};
use hull_core::{ProjectId, SeatId};
use serde::Deserialize;
use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const OUTPUT_LIMIT: usize = 1024 * 1024;
const ERROR_LIMIT: usize = 1200;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PullRequestState {
    Draft,
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PullRequestReview {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

/// Checks on the latest commit, counted by outcome.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PullRequestChecks {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PullRequest {
    pub number: u64,
    /// As GitHub reports it. Callers strip control and bidirectional characters before display.
    pub title: String,
    pub branch: String,
    pub url: String,
    pub state: PullRequestState,
    pub review: Option<PullRequestReview>,
    pub checks: PullRequestChecks,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PullRequestLookup {
    Found(PullRequest),
    /// GitHub can answer for this checkout once the user signs `gh` in.
    SignInRequired,
    /// Nothing to show: no pull request, no GitHub checkout or a lookup the user cannot fix.
    NoPullRequest,
}

impl Runtime {
    /// Finds the pull request for the branch the seat's checkout is on. Read-only; it runs the
    /// user's `gh` once with a timeout and never retries.
    pub async fn seat_pull_request(&self, project: ProjectId, seat: SeatId) -> PullRequestLookup {
        let folder = match self.seat_working_directory(project, seat).await {
            Ok(folder) => folder,
            Err(error) => return nothing_to_show(&error.to_string()),
        };
        let Some(environment) = self.inner.shell_environment.current() else {
            return nothing_to_show("The login shell environment is unavailable.");
        };
        pull_request(&folder, environment.values.clone()).await
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    number: u64,
    title: String,
    head_ref_name: String,
    state: String,
    is_draft: bool,
    url: String,
    review_decision: Option<String>,
    status_check_rollup: Option<Vec<Check>>,
}

/// A check run (`status`, `conclusion`) or a commit status (`state`).
#[derive(Deserialize)]
struct Check {
    status: Option<String>,
    conclusion: Option<String>,
    state: Option<String>,
}

async fn pull_request(folder: &Path, environment: Vec<(OsString, OsString)>) -> PullRequestLookup {
    let message = match run_gh(folder, environment).await {
        Ok(output) => return parse(&output),
        Err(message) => message,
    };
    // gh asks for a sign-in before it looks at the folder, so it counts only where there is a
    // GitHub remote. ponytail: an Enterprise host without "github" in its URL shows nothing.
    if message.contains("gh auth login")
        && crate::project_git::git(folder, &["remote", "-v"], None)
            .await
            .is_ok_and(|(remotes, _)| String::from_utf8_lossy(&remotes).contains("github"))
    {
        PullRequestLookup::SignInRequired
    } else {
        nothing_to_show(&message)
    }
}

fn nothing_to_show(reason: &str) -> PullRequestLookup {
    tracing::debug!(%reason, "no pull request to show");
    PullRequestLookup::NoPullRequest
}

fn parse(output: &[u8]) -> PullRequestLookup {
    let Ok(raw) = serde_json::from_slice::<Raw>(output) else {
        return nothing_to_show("GitHub returned an unexpected answer.");
    };
    let state = match (raw.state.as_str(), raw.is_draft) {
        ("OPEN", true) => PullRequestState::Draft,
        ("OPEN", false) => PullRequestState::Open,
        ("MERGED", _) => PullRequestState::Merged,
        ("CLOSED", _) => PullRequestState::Closed,
        _ => return nothing_to_show("GitHub returned an unexpected state."),
    };
    let review = match raw.review_decision.as_deref() {
        Some("APPROVED") => Some(PullRequestReview::Approved),
        Some("CHANGES_REQUESTED") => Some(PullRequestReview::ChangesRequested),
        Some("REVIEW_REQUIRED") => Some(PullRequestReview::ReviewRequired),
        _ => None,
    };
    let mut checks = PullRequestChecks::default();
    for check in raw.status_check_rollup.unwrap_or_default() {
        let outcome = match (check.status.as_deref(), check.conclusion.as_deref()) {
            (Some(status), _) if status != "COMPLETED" => &mut checks.pending,
            (_, Some("SUCCESS" | "NEUTRAL" | "SKIPPED")) => &mut checks.passed,
            (_, Some(_)) => &mut checks.failed,
            (_, None) => match check.state.as_deref() {
                Some("SUCCESS") => &mut checks.passed,
                Some("PENDING" | "EXPECTED") => &mut checks.pending,
                _ => &mut checks.failed,
            },
        };
        *outcome += 1;
    }
    PullRequestLookup::Found(PullRequest {
        number: raw.number,
        title: raw.title,
        branch: raw.head_ref_name,
        url: raw.url,
        state,
        review,
        checks,
    })
}

/// Runs `gh pr view` in the checkout. Failure carries `gh`'s own message, or ours.
async fn run_gh(folder: &Path, environment: Vec<(OsString, OsString)>) -> Result<Vec<u8>, String> {
    let mut child = Command::new("gh")
        .args([
            "pr",
            "view",
            "--json",
            "number,title,headRefName,state,isDraft,url,reviewDecision,statusCheckRollup",
        ])
        .current_dir(folder)
        .env_clear()
        .envs(environment)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .map_err(|error| format!("The GitHub CLI (gh) couldn't start: {error}"))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("The GitHub CLI (gh) couldn't start.".into());
    };
    let result = tokio::time::timeout(TIMEOUT, async {
        tokio::try_join!(
            child.wait(),
            read_limited(stdout, OUTPUT_LIMIT, None, CancellationToken::new()),
            read_limited(stderr, ERROR_LIMIT, None, CancellationToken::new())
        )
    })
    .await;
    let Ok(result) = result else {
        if let Some(id) = child.id() {
            terminate_process_group(&mut child, id).await;
        }
        return Err("GitHub took too long to answer.".into());
    };
    let (status, (output, truncated), (error, _)) =
        result.map_err(|_| "The GitHub lookup failed.".to_owned())?;
    if status.success() && !truncated {
        Ok(output)
    } else {
        Err(String::from_utf8_lossy(&error).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::{PullRequestLookup, pull_request};
    use std::os::unix::fs::PermissionsExt as _;

    #[tokio::test]
    async fn a_signed_out_gh_is_only_reported_for_a_github_checkout() {
        let root = tempfile::tempdir().unwrap();
        let gh = root.path().join("gh");
        std::fs::write(
            &gh,
            "#!/bin/sh\necho 'To get started with GitHub CLI, please run:  gh auth login' >&2\nexit 4\n",
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("/usr/bin/git")
                .current_dir(root.path())
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };
        let environment = vec![("PATH".into(), root.path().into())];
        git(&["init", "--quiet"]);
        assert_eq!(
            pull_request(root.path(), environment.clone()).await,
            PullRequestLookup::NoPullRequest
        );
        git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/example/repo.git",
        ]);
        assert_eq!(
            pull_request(root.path(), environment).await,
            PullRequestLookup::SignInRequired
        );
    }
}
