use super::super::{GitHubSkillInstallIssue, GitHubSkillRepositoryId, GitHubSkillScanIssue};
use super::validation::{safe_git_path, valid_sha};
use super::{API_RESPONSE_BYTE_LIMIT, SKILL_FILE_BYTE_LIMIT};
use crate::web_fetch::network::{AddressResolutionError, pinned_https_client, resolve_global_host};
use futures_util::StreamExt;
use serde::Deserialize;
use std::{collections::HashSet, time::Duration};
use url::Url;

const API_HOST: &str = "api.github.com";
const RAW_HOST: &str = "raw.githubusercontent.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RequestFailure {
    NotFound,
    AccessDenied,
    RateLimited,
    ServiceUnavailable,
    NetworkUnavailable,
    RequestTimedOut,
    InvalidResponse,
    ResponseTooLarge,
}

#[derive(Deserialize)]
struct CommitSummary {
    sha: String,
    commit: CommitDetails,
}

#[derive(Deserialize)]
struct CommitDetails {
    tree: TreeReference,
}

#[derive(Deserialize)]
struct TreeReference {
    sha: String,
}

#[derive(Deserialize)]
struct CommitObject {
    sha: String,
    tree: TreeReference,
}

#[derive(Deserialize)]
pub(super) struct TreeResponse {
    pub(super) sha: String,
    pub(super) truncated: bool,
    pub(super) tree: Vec<TreeEntry>,
}

#[derive(Clone, Deserialize)]
pub(super) struct TreeEntry {
    pub(super) path: String,
    pub(super) mode: String,
    #[serde(rename = "type")]
    pub(super) object_type: String,
    pub(super) sha: String,
    pub(super) size: Option<u64>,
}

#[derive(Deserialize)]
struct CompareResponse {
    status: String,
    files: Vec<CompareFile>,
}

#[derive(Deserialize)]
pub(super) struct CompareFile {
    pub(super) filename: String,
    pub(super) additions: u64,
    pub(super) deletions: u64,
}

pub(super) struct PinnedGitHubClient {
    api: reqwest::Client,
    raw: reqwest::Client,
}

impl PinnedGitHubClient {
    pub(super) async fn connect() -> Result<Self, RequestFailure> {
        let api_addresses = resolve_global_host(API_HOST)
            .await
            .map_err(map_address_failure)?;
        let raw_addresses = resolve_global_host(RAW_HOST)
            .await
            .map_err(map_address_failure)?;
        let api = pinned_https_client(API_HOST, &api_addresses)
            .map_err(|_| RequestFailure::NetworkUnavailable)?;
        let raw = pinned_https_client(RAW_HOST, &raw_addresses)
            .map_err(|_| RequestFailure::NetworkUnavailable)?;
        Ok(Self { api, raw })
    }

    async fn get(
        &self,
        host: GitHubHost,
        url: Url,
        byte_limit: usize,
    ) -> Result<Vec<u8>, RequestFailure> {
        if url.scheme() != "https" || url.host_str() != Some(host.name()) {
            return Err(RequestFailure::InvalidResponse);
        }
        let client = match host {
            GitHubHost::Api => &self.api,
            GitHubHost::Raw => &self.raw,
        };
        let response = client
            .get(url)
            .timeout(REQUEST_TIMEOUT)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .header(reqwest::header::USER_AGENT, "Hull")
            .header(
                reqwest::header::ACCEPT,
                match host {
                    GitHubHost::Api => "application/vnd.github+json",
                    GitHubHost::Raw => "application/octet-stream",
                },
            )
            .send()
            .await
            .map_err(|error| map_request_error(&error))?;
        if !response.status().is_success() {
            return Err(map_status(&response));
        }
        if response
            .content_length()
            .is_some_and(|length| length > byte_limit as u64)
        {
            return Err(RequestFailure::ResponseTooLarge);
        }
        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| map_request_error(&error))?;
            let Some(new_length) = body.len().checked_add(chunk.len()) else {
                return Err(RequestFailure::ResponseTooLarge);
            };
            if new_length > byte_limit {
                return Err(RequestFailure::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    pub(super) async fn latest_commit(
        &self,
        repository: &GitHubSkillRepositoryId,
    ) -> Result<(String, String), RequestFailure> {
        let mut url = api_url(repository, &["commits"])?;
        url.query_pairs_mut().append_pair("per_page", "1");
        let bytes = self
            .get(GitHubHost::Api, url, API_RESPONSE_BYTE_LIMIT)
            .await?;
        let commits: Vec<CommitSummary> =
            serde_json::from_slice(&bytes).map_err(|_| RequestFailure::InvalidResponse)?;
        let commit = commits.first().ok_or(RequestFailure::NotFound)?;
        if !valid_sha(&commit.sha) || !valid_sha(&commit.commit.tree.sha) {
            return Err(RequestFailure::InvalidResponse);
        }
        Ok((commit.sha.clone(), commit.commit.tree.sha.clone()))
    }

    pub(super) async fn commit_tree(
        &self,
        repository: &GitHubSkillRepositoryId,
        commit_sha: &str,
    ) -> Result<String, RequestFailure> {
        let url = api_url(repository, &["git", "commits", commit_sha])?;
        let bytes = self
            .get(GitHubHost::Api, url, API_RESPONSE_BYTE_LIMIT)
            .await?;
        let commit: CommitObject =
            serde_json::from_slice(&bytes).map_err(|_| RequestFailure::InvalidResponse)?;
        if commit.sha != commit_sha || !valid_sha(&commit.tree.sha) {
            return Err(RequestFailure::InvalidResponse);
        }
        Ok(commit.tree.sha)
    }

    pub(super) async fn recursive_tree(
        &self,
        repository: &GitHubSkillRepositoryId,
        tree_sha: &str,
    ) -> Result<TreeResponse, RequestFailure> {
        let mut url = api_url(repository, &["git", "trees", tree_sha])?;
        url.query_pairs_mut().append_pair("recursive", "1");
        let bytes = self
            .get(GitHubHost::Api, url, API_RESPONSE_BYTE_LIMIT)
            .await?;
        let tree: TreeResponse =
            serde_json::from_slice(&bytes).map_err(|_| RequestFailure::InvalidResponse)?;
        validate_tree_response(&tree, tree_sha)?;
        Ok(tree)
    }

    /// Lists the files changed between two commits, as GitHub's compare reports them.
    pub(super) async fn compare(
        &self,
        repository: &GitHubSkillRepositoryId,
        base: &str,
        head: &str,
    ) -> Result<Vec<CompareFile>, RequestFailure> {
        if !valid_sha(base) || !valid_sha(head) {
            return Err(RequestFailure::InvalidResponse);
        }
        let mut url = api_url(repository, &["compare", &format!("{base}...{head}")])?;
        url.query_pairs_mut().append_pair("per_page", "1");
        let bytes = self
            .get(GitHubHost::Api, url, API_RESPONSE_BYTE_LIMIT)
            .await?;
        let compare: CompareResponse =
            serde_json::from_slice(&bytes).map_err(|_| RequestFailure::InvalidResponse)?;
        // A diverged comparison counts lines from the merge base, not the installed commit.
        Ok(if compare.status == "ahead" {
            compare.files
        } else {
            Vec::new()
        })
    }

    pub(super) async fn raw_file(
        &self,
        repository: &GitHubSkillRepositoryId,
        commit_sha: &str,
        path: &str,
    ) -> Result<Vec<u8>, RequestFailure> {
        let url = raw_url(repository, commit_sha, path)?;
        self.get(GitHubHost::Raw, url, SKILL_FILE_BYTE_LIMIT).await
    }
}

pub(super) fn validate_tree_response(
    tree: &TreeResponse,
    expected_tree_sha: &str,
) -> Result<(), RequestFailure> {
    let mut paths = HashSet::new();
    if !valid_sha(expected_tree_sha)
        || tree.sha != expected_tree_sha
        || tree
            .tree
            .iter()
            .any(|entry| !valid_sha(&entry.sha) || !paths.insert(entry.path.as_str()))
    {
        return Err(RequestFailure::InvalidResponse);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum GitHubHost {
    Api,
    Raw,
}

impl GitHubHost {
    fn name(self) -> &'static str {
        match self {
            Self::Api => API_HOST,
            Self::Raw => RAW_HOST,
        }
    }
}

fn api_url(repository: &GitHubSkillRepositoryId, suffix: &[&str]) -> Result<Url, RequestFailure> {
    let mut url =
        Url::parse("https://api.github.com/").map_err(|_| RequestFailure::InvalidResponse)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| RequestFailure::InvalidResponse)?;
        segments.pop_if_empty();
        segments.push("repos");
        segments.push(&repository.owner);
        segments.push(&repository.repo);
        for segment in suffix {
            segments.push(segment);
        }
    }
    Ok(url)
}

fn raw_url(
    repository: &GitHubSkillRepositoryId,
    commit_sha: &str,
    path: &str,
) -> Result<Url, RequestFailure> {
    if !valid_sha(commit_sha) || !safe_git_path(path) {
        return Err(RequestFailure::InvalidResponse);
    }
    let mut url = Url::parse("https://raw.githubusercontent.com/")
        .map_err(|_| RequestFailure::InvalidResponse)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| RequestFailure::InvalidResponse)?;
        segments.pop_if_empty();
        segments.push(&repository.owner);
        segments.push(&repository.repo);
        segments.push(commit_sha);
        for segment in path.split('/') {
            segments.push(segment);
        }
    }
    Ok(url)
}

fn map_address_failure(error: AddressResolutionError) -> RequestFailure {
    match error {
        AddressResolutionError::Unavailable | AddressResolutionError::Unsafe => {
            RequestFailure::NetworkUnavailable
        }
    }
}

fn map_request_error(error: &reqwest::Error) -> RequestFailure {
    if error.is_timeout() {
        RequestFailure::RequestTimedOut
    } else {
        RequestFailure::NetworkUnavailable
    }
}

fn map_status(response: &reqwest::Response) -> RequestFailure {
    map_status_code(response.status().as_u16(), response.headers())
}

fn map_status_code(status: u16, headers: &reqwest::header::HeaderMap) -> RequestFailure {
    match status {
        401 => RequestFailure::AccessDenied,
        403 if headers
            .get("x-ratelimit-remaining")
            .and_then(|value| value.to_str().ok())
            == Some("0")
            || headers.contains_key("retry-after") =>
        {
            RequestFailure::RateLimited
        }
        403 => RequestFailure::AccessDenied,
        404 | 410 => RequestFailure::NotFound,
        408 => RequestFailure::RequestTimedOut,
        429 => RequestFailure::RateLimited,
        500..=599 => RequestFailure::ServiceUnavailable,
        _ => RequestFailure::InvalidResponse,
    }
}

pub(super) fn scan_issue(error: RequestFailure) -> GitHubSkillScanIssue {
    match error {
        RequestFailure::NotFound => GitHubSkillScanIssue::NotFoundOrUnavailable,
        RequestFailure::AccessDenied => GitHubSkillScanIssue::AccessDenied,
        RequestFailure::RateLimited => GitHubSkillScanIssue::RateLimited,
        RequestFailure::ServiceUnavailable => GitHubSkillScanIssue::ServiceUnavailable,
        RequestFailure::NetworkUnavailable => GitHubSkillScanIssue::NetworkUnavailable,
        RequestFailure::RequestTimedOut => GitHubSkillScanIssue::RequestTimedOut,
        RequestFailure::InvalidResponse => GitHubSkillScanIssue::InvalidResponse,
        RequestFailure::ResponseTooLarge => GitHubSkillScanIssue::ResponseTooLarge,
    }
}

pub(super) fn install_issue(error: RequestFailure) -> GitHubSkillInstallIssue {
    match error {
        RequestFailure::NotFound => GitHubSkillInstallIssue::RepositoryUnavailable,
        RequestFailure::AccessDenied => GitHubSkillInstallIssue::AccessDenied,
        RequestFailure::RateLimited => GitHubSkillInstallIssue::RateLimited,
        RequestFailure::ServiceUnavailable => GitHubSkillInstallIssue::RepositoryUnavailable,
        RequestFailure::NetworkUnavailable => GitHubSkillInstallIssue::NetworkUnavailable,
        RequestFailure::RequestTimedOut => GitHubSkillInstallIssue::RequestTimedOut,
        RequestFailure::InvalidResponse => GitHubSkillInstallIssue::InvalidResponse,
        RequestFailure::ResponseTooLarge => GitHubSkillInstallIssue::ResponseTooLarge,
    }
}
