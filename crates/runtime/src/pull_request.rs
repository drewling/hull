//! Read-only lookup of the GitHub pull request for a seat's checkout, through the user's `gh`.

use crate::Runtime;
use crate::bounded_process::{read_limited, terminate_process_group};
use hull_core::{ProjectId, SeatId};
use serde::Deserialize;
use std::{ffi::OsString, io, path::Path, process::Stdio, time::Duration};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const OUTPUT_LIMIT: usize = 1024 * 1024;
const ERROR_LIMIT: usize = 300;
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
    /// The checkout is on a branch GitHub has no pull request for.
    NoPullRequest,
    /// Nothing to look up: a detached checkout, a folder outside Git or no GitHub remote.
    NotApplicable,
    /// `gh` is missing or signed out, GitHub is unreachable or the lookup failed.
    Unavailable(String),
}

impl Runtime {
    /// Finds the pull request for the branch the seat's checkout is on. Read-only; it runs the
    /// user's `gh` once with a timeout and never retries.
    pub async fn seat_pull_request(&self, project: ProjectId, seat: SeatId) -> PullRequestLookup {
        let folder = match self.seat_working_directory(project, seat).await {
            Ok(folder) => folder,
            Err(error) => return PullRequestLookup::Unavailable(error.to_string()),
        };
        let Some(environment) = self.inner.shell_environment.as_ref() else {
            return PullRequestLookup::Unavailable(
                "The login shell environment is unavailable.".into(),
            );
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
    match run_gh(folder, environment).await {
        Ok(output) => parse(&output),
        Err(message) => classify(&message),
    }
}

fn parse(output: &[u8]) -> PullRequestLookup {
    let Ok(raw) = serde_json::from_slice::<Raw>(output) else {
        return PullRequestLookup::Unavailable("GitHub returned an unexpected answer.".into());
    };
    let state = match (raw.state.as_str(), raw.is_draft) {
        ("OPEN", true) => PullRequestState::Draft,
        ("OPEN", false) => PullRequestState::Open,
        ("MERGED", _) => PullRequestState::Merged,
        ("CLOSED", _) => PullRequestState::Closed,
        _ => return PullRequestLookup::Unavailable("GitHub returned an unexpected answer.".into()),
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

/// `gh pr view` says "no pull requests found" for a branch without one; every other failure
/// means the answer is unknown.
fn classify(message: &str) -> PullRequestLookup {
    let lower = message.to_lowercase();
    if lower.contains("no pull requests found") {
        PullRequestLookup::NoPullRequest
    } else if [
        "not on any branch",
        "not a git repository",
        "none of the git remotes",
    ]
    .iter()
    .any(|text| lower.contains(text))
    {
        PullRequestLookup::NotApplicable
    } else {
        let message = message.trim();
        PullRequestLookup::Unavailable(if message.is_empty() {
            "The GitHub lookup failed.".into()
        } else {
            message.chars().take(ERROR_LIMIT).collect()
        })
    }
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
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                "The GitHub CLI (gh) isn't installed. Install it, then sign in with gh auth login."
                    .to_owned()
            } else {
                "The GitHub CLI (gh) couldn't start.".to_owned()
            }
        })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("The GitHub CLI (gh) couldn't start.".into());
    };
    let result = tokio::time::timeout(TIMEOUT, async {
        tokio::try_join!(
            child.wait(),
            read_limited(stdout, OUTPUT_LIMIT, None, CancellationToken::new()),
            read_limited(stderr, ERROR_LIMIT * 4, None, CancellationToken::new())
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
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    use super::*;

    fn git(directory: &Path, arguments: &[&str]) {
        assert!(
            Command::new("git")
                .current_dir(directory)
                .args(arguments)
                .status()
                .unwrap()
                .success()
        );
    }

    /// A `gh` that answers by the branch checked out where it runs, as the real one does.
    fn fake_gh(directory: &Path) {
        fs::create_dir_all(directory).unwrap();
        let script = directory.join("gh");
        fs::write(
            &script,
            r#"#!/bin/sh
case "$(git branch --show-current)" in
  feature-one) echo '{"number":11,"title":"First change","headRefName":"feature-one","state":"OPEN","isDraft":false,"url":"https://github.com/o/r/pull/11","reviewDecision":"CHANGES_REQUESTED","statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"},{"status":"COMPLETED","conclusion":"SUCCESS"},{"state":"PENDING"}]}' ;;
  feature-two) echo '{"number":22,"title":"Second","headRefName":"feature-two","state":"OPEN","isDraft":true,"url":"https://github.com/o/r/pull/22","reviewDecision":"","statusCheckRollup":null}' ;;
  "") echo 'could not determine current branch: failed to run git: not on any branch' >&2; exit 1 ;;
  unauthenticated) echo 'HTTP 401: Bad credentials' >&2; exit 1 ;;
  *) echo 'no pull requests found for branch "x"' >&2; exit 1 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn each_worktree_finds_its_own_pull_request_and_failures_stay_distinct() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(
            &main,
            &[
                "-c",
                "user.name=Hull",
                "-c",
                "user.email=hull@example.test",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "initial",
            ],
        );
        let worktree = |branch: &str| {
            let path = root.path().join(branch);
            git(
                &main,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    branch,
                    path.to_str().unwrap(),
                ],
            );
            path
        };
        let (one, two, none, signed_out) = (
            worktree("feature-one"),
            worktree("feature-two"),
            worktree("feature-three"),
            worktree("unauthenticated"),
        );
        let tools = root.path().join("bin");
        fake_gh(&tools);
        let path = format!("{}:/usr/bin:/bin", tools.display());
        let environment = || vec![(OsString::from("PATH"), OsString::from(&path))];

        let PullRequestLookup::Found(first) = pull_request(&one, environment()).await else {
            panic!("feature-one has a pull request");
        };
        assert_eq!(
            (first.number, first.state, first.review, first.checks),
            (
                11,
                PullRequestState::Open,
                Some(PullRequestReview::ChangesRequested),
                PullRequestChecks {
                    passed: 1,
                    failed: 1,
                    pending: 1
                }
            )
        );
        let PullRequestLookup::Found(second) = pull_request(&two, environment()).await else {
            panic!("feature-two has a pull request");
        };
        assert_eq!(
            (
                second.number,
                second.state,
                second.review,
                second.branch.as_str()
            ),
            (22, PullRequestState::Draft, None, "feature-two")
        );
        assert_eq!(
            pull_request(&none, environment()).await,
            PullRequestLookup::NoPullRequest
        );
        assert!(matches!(
            pull_request(&signed_out, environment()).await,
            PullRequestLookup::Unavailable(message) if message.contains("401")
        ));
        assert!(matches!(
            pull_request(&one, vec![(OsString::from("PATH"), OsString::from("/nonexistent"))]).await,
            PullRequestLookup::Unavailable(message) if message.contains("isn't installed")
        ));
        git(&one, &["checkout", "-q", "--detach"]);
        assert_eq!(
            pull_request(&one, environment()).await,
            PullRequestLookup::NotApplicable
        );
    }
}
