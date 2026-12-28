//! Read-only lookup of the GitHub pull request for a seat's checkout, through the user's `gh`.

use crate::Runtime;
use crate::bounded_process::{read_limited, spawn_process_tree};
use hull_core::{ProjectId, SeatId};
use serde::Deserialize;
use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const OUTPUT_LIMIT: usize = 1024 * 1024;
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

impl Runtime {
    /// Finds the pull request for the branch the seat's checkout is on. Read-only; it runs the
    /// user's `gh` once with a timeout and never retries. `Ok(None)` is `gh` saying the branch
    /// has none; anything it could not answer, including a missing or signed-out `gh`, is an
    /// error.
    pub async fn seat_pull_request(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<PullRequest>, &'static str> {
        let found = async {
            let folder = self
                .seat_working_directory(project, seat)
                .await
                .map_err(|_| "no checkout folder")?;
            let environment = self.inner.shell_environment.current();
            let environment = environment.ok_or("no shell environment")?;
            match run_gh(&folder, environment.values.clone()).await? {
                Some(output) => parse(&output).map(Some),
                None => Ok(None),
            }
        };
        // The header stays quiet; the log says why.
        found
            .await
            .inspect_err(|failure| tracing::debug!(failure, "no pull request to show"))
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

fn parse(output: &[u8]) -> Result<PullRequest, &'static str> {
    let raw = serde_json::from_slice::<Raw>(output).map_err(|_| "unreadable gh output")?;
    let state = match (raw.state.as_str(), raw.is_draft) {
        ("OPEN", true) => PullRequestState::Draft,
        ("OPEN", false) => PullRequestState::Open,
        ("MERGED", _) => PullRequestState::Merged,
        ("CLOSED", _) => PullRequestState::Closed,
        _ => return Err("unknown pull request state"),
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
    Ok(PullRequest {
        number: raw.number,
        title: raw.title,
        branch: raw.head_ref_name,
        url: raw.url,
        state,
        review,
        checks,
    })
}

/// Runs `gh pr view` in the checkout.
async fn run_gh(
    folder: &Path,
    environment: Vec<(OsString, OsString)>,
) -> Result<Option<Vec<u8>>, &'static str> {
    #[cfg(unix)]
    let mut command = Command::new("gh");
    #[cfg(windows)]
    let mut command = {
        let path = environment
            .iter()
            .rfind(|(key, _)| key.eq_ignore_ascii_case("Path"))
            .map(|(_, value)| value.as_os_str())
            .unwrap_or_default();
        let gh = crate::bounded_process::windows_path_executable(path, "gh.exe")
            .map_err(|_| "gh did not start")?;
        Command::new(gh)
    };
    command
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
        .stderr(Stdio::piped());
    let mut child = spawn_process_tree(&mut command).map_err(|_| "gh did not start")?;
    let stdout = child.stdout.take().ok_or("gh output unavailable")?;
    let stderr = child.stderr.take().ok_or("gh output unavailable")?;
    let result = tokio::time::timeout(TIMEOUT, async {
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
        return Err("gh timed out");
    };
    let (status, (output, truncated), (error, _)) =
        result.map_err(|_| "gh output could not be read")?;
    if !status.success() {
        if String::from_utf8_lossy(&error).contains("no pull requests found") {
            return Ok(None);
        }
        return Err("gh exited with an error: signed out or offline");
    }
    if truncated {
        return Err("gh output too large");
    }
    Ok(Some(output))
}
