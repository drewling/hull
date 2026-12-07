//! In-place updates from GitHub Releases.
//!
//! Trust model: the archive comes over TLS from this repository's release, must match the
//! release's `SHA256SUMS.txt`, and must carry a valid signature with the same identifier and
//! Team ID as the running bundle. Any failure removes the staged files and leaves the running
//! app untouched.

use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

const RELEASES_URL: &str = "https://api.github.com/repos/drewling/hull/releases?per_page=10";
const DOWNLOAD_PREFIX: &str = "https://github.com/drewling/hull/releases/download/";
const RELEASE_LIST_BYTE_LIMIT: usize = 1024 * 1024;
const CHECKSUMS_BYTE_LIMIT: usize = 4096;
const ARCHIVE_BYTE_LIMIT: u64 = 512 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const STAGING_PREFIX: &str = ".Hull-update-";
const BACKUP_SUFFIX: &str = ".previous";
const TOOL_OUTPUT_LIMIT: usize = 300;

/// What the UI should do about a failed update step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateErrorKind {
    /// GitHub was unreachable or answered unexpectedly. Retry later.
    Network,
    /// The download failed a check and was discarded.
    Verification,
    /// Hull cannot replace this installation, or the replacement failed and was rolled back.
    Install,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("could not reach GitHub Releases: {0}")]
    Network(#[from] reqwest::Error),
    #[error("GitHub Releases sent an unexpected response: {0}")]
    Response(&'static str),
    #[error("the update download is larger than the {limit} byte limit")]
    TooLarge { limit: u64 },
    #[error("the update does not match the release checksum")]
    ChecksumMismatch,
    #[error("the update is not signed correctly: {0}")]
    SignatureInvalid(String),
    #[error("the update is signed by a different identity than the running Hull")]
    IdentityMismatch,
    #[error("`{tool}` failed: {detail}")]
    Tool { tool: &'static str, detail: String },
    #[error("Hull is not running from an app bundle, so it cannot update itself")]
    NotInBundle,
    #[error("`{version}` is not a Hull version")]
    InvalidVersion { version: String },
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
}

impl UpdateError {
    #[must_use]
    pub fn kind(&self) -> UpdateErrorKind {
        match self {
            Self::Network(_) | Self::Response(_) => UpdateErrorKind::Network,
            Self::TooLarge { .. }
            | Self::ChecksumMismatch
            | Self::SignatureInvalid(_)
            | Self::IdentityMismatch => UpdateErrorKind::Verification,
            Self::Tool { .. }
            | Self::NotInBundle
            | Self::InvalidVersion { .. }
            | Self::Io { .. } => UpdateErrorKind::Install,
        }
    }
}

fn io_error(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> UpdateError {
    let path = path.to_path_buf();
    move |source| UpdateError::Io {
        action,
        path,
        source,
    }
}

/// A newer release that can be downloaded and installed.
#[derive(Clone, Debug)]
pub struct AvailableUpdate {
    /// Release tag such as `v0.1.0-alpha.6`.
    pub version: String,
    /// Release notes in Markdown.
    pub notes: String,
    /// The release warns that Hull starts with a fresh database.
    pub resets_data: bool,
    archive_name: String,
    archive_url: String,
    checksums_url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Identifier {
    Number(u64),
    Text(String),
}

/// `X.Y.Z` with an optional `-prerelease` of dot-separated identifiers, ordered like semver.
#[derive(Debug, Eq, PartialEq)]
struct Version {
    core: [u64; 3],
    prerelease: Vec<Identifier>,
}

impl Version {
    fn parse(tag: &str) -> Option<Self> {
        let text = tag.strip_prefix('v').unwrap_or(tag);
        let (core, prerelease) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.').map(|part| part.parse::<u64>().ok());
        let version = [numbers.next()??, numbers.next()??, numbers.next()??];
        if numbers.next().is_some() {
            return None;
        }
        let prerelease = match prerelease {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|part| match part.parse::<u64>() {
                    _ if part.is_empty() => None,
                    Ok(number) => Some(Identifier::Number(number)),
                    Err(_) => Some(Identifier::Text(part.to_owned())),
                })
                .collect::<Option<_>>()?,
        };
        Some(Self {
            core: version,
            prerelease,
        })
    }

    fn is_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        // A release outranks its own prereleases; otherwise identifiers compare left to right.
        self.core
            .cmp(&other.core)
            .then_with(|| other.is_prerelease().cmp(&self.is_prerelease()))
            .then_with(|| self.prerelease.cmp(&other.prerelease))
    }
}

/// Picks the highest non-draft release newer than `current`. Stable builds ignore prereleases.
fn select_update(
    current: &str,
    releases: Vec<Release>,
) -> Result<Option<AvailableUpdate>, UpdateError> {
    let current = Version::parse(current).ok_or_else(|| UpdateError::InvalidVersion {
        version: current.to_owned(),
    })?;
    let mut best: Option<(Version, AvailableUpdate)> = None;
    for release in releases {
        let Some(version) = Version::parse(&release.tag_name) else {
            continue;
        };
        if release.draft
            || version <= current
            || ((release.prerelease || version.is_prerelease()) && !current.is_prerelease())
            || best.as_ref().is_some_and(|(top, _)| *top >= version)
        {
            continue;
        }
        let archive_name = format!("Hull-{}-macos-arm64.zip", release.tag_name);
        let url_of = |name: &str| {
            release
                .assets
                .iter()
                .find(|asset| asset.name == name)
                .map(|asset| asset.browser_download_url.clone())
                .filter(|url| url.starts_with(DOWNLOAD_PREFIX))
        };
        let (Some(archive_url), Some(checksums_url)) =
            (url_of(&archive_name), url_of("SHA256SUMS.txt"))
        else {
            continue;
        };
        let notes = release.body.unwrap_or_default();
        let update = AvailableUpdate {
            version: release.tag_name,
            resets_data: notes_reset_data(&notes),
            notes,
            archive_name,
            archive_url,
            checksums_url,
        };
        best = Some((version, update));
    }
    Ok(best.map(|(_, update)| update))
}

/// The release workflow adds a `> [!IMPORTANT]` block about data when the store schema changed.
fn notes_reset_data(notes: &str) -> bool {
    let mut lines = notes.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line.eq_ignore_ascii_case("> [!IMPORTANT]") {
            let block: Vec<&str> = lines
                .by_ref()
                .take_while(|line| line.starts_with('>'))
                .collect();
            if block
                .iter()
                .any(|line| line.to_ascii_lowercase().contains("data"))
            {
                return true;
            }
        }
    }
    false
}

fn client() -> Result<reqwest::Client, UpdateError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        let allowed = attempt.url().scheme() == "https"
            && attempt.url().host_str().is_some_and(|host| {
                host == "github.com" || host.ends_with(".githubusercontent.com")
            });
        if allowed && attempt.previous().len() < 5 {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    Ok(reqwest::Client::builder()
        .redirect(policy)
        .referer(false)
        .user_agent("Hull")
        .build()?)
}

async fn get(client: &reqwest::Client, url: &str) -> Result<reqwest::Response, UpdateError> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(UpdateError::Response("the request was refused"))
    }
}

async fn get_bounded(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
) -> Result<Vec<u8>, UpdateError> {
    let response = get(client, url).await?.error_for_status()?;
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(UpdateError::TooLarge {
                limit: limit as u64,
            });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Checks GitHub Releases for a version newer than `current` (a tag such as `v0.1.0-alpha.5`).
///
/// # Errors
/// Returns an error if GitHub is unreachable, answers unexpectedly, or `current` is not a version.
pub async fn check_for_update(current: &str) -> Result<Option<AvailableUpdate>, UpdateError> {
    let client = client()?;
    let body = tokio::time::timeout(
        REQUEST_TIMEOUT,
        get_bounded(&client, RELEASES_URL, RELEASE_LIST_BYTE_LIMIT),
    )
    .await
    .map_err(|_| UpdateError::Response("the request timed out"))??;
    let releases = serde_json::from_slice(&body)
        .map_err(|_| UpdateError::Response("the release list is not valid"))?;
    select_update(current, releases)
}

/// A verified new bundle waiting beside the running one. Dropping it deletes the staged files.
#[derive(Debug)]
pub struct StagedUpdate {
    _staging: tempfile::TempDir,
    new_bundle: PathBuf,
    bundle: PathBuf,
}

/// Downloads and verifies an update, staging it on the same volume as the running bundle.
///
/// # Errors
/// Returns an error if the download, checksum, signature or identity check fails, or Hull is not
/// running from a writable app bundle. Nothing is left behind and the running app is untouched.
pub async fn download_update(update: &AvailableUpdate) -> Result<StagedUpdate, UpdateError> {
    let bundle = running_bundle()?;
    let parent = bundle.parent().ok_or(UpdateError::NotInBundle)?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(io_error("create update folder in", parent))?;
    let client = client()?;
    let sums = get_bounded(&client, &update.checksums_url, CHECKSUMS_BYTE_LIMIT).await?;
    let expected = checksum_for(&String::from_utf8_lossy(&sums), &update.archive_name).ok_or(
        UpdateError::Response("the checksum file has no entry for the update"),
    )?;
    let archive = staging.path().join(&update.archive_name);
    let actual = tokio::time::timeout(
        DOWNLOAD_TIMEOUT,
        download_archive(&client, &update.archive_url, &archive),
    )
    .await
    .map_err(|_| UpdateError::Response("the download timed out"))??;
    let new_bundle = verify_archive(staging.path(), &archive, &actual, &expected, &bundle).await?;
    Ok(StagedUpdate {
        _staging: staging,
        new_bundle,
        bundle,
    })
}

fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

/// Streams the archive to `path` and returns its SHA-256.
async fn download_archive(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
) -> Result<String, UpdateError> {
    let response = get(client, url).await?;
    if response
        .content_length()
        .is_some_and(|length| length > ARCHIVE_BYTE_LIMIT)
    {
        return Err(UpdateError::TooLarge {
            limit: ARCHIVE_BYTE_LIMIT,
        });
    }
    let mut file = std::fs::File::create(path).map_err(io_error("create", path))?;
    let mut hasher = Sha256::new();
    let mut written = 0_u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        written = written.saturating_add(chunk.len() as u64);
        if written > ARCHIVE_BYTE_LIMIT {
            return Err(UpdateError::TooLarge {
                limit: ARCHIVE_BYTE_LIMIT,
            });
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(io_error("write", path))?;
    }
    file.flush().map_err(io_error("write", path))?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Checks the hash, unpacks the archive and requires a valid signature from the same identity as
/// `running`. Returns the path of the unpacked bundle inside `staging`.
async fn verify_archive(
    staging: &Path,
    archive: &Path,
    actual: &str,
    expected: &str,
    running: &Path,
) -> Result<PathBuf, UpdateError> {
    if actual != expected {
        return Err(UpdateError::ChecksumMismatch);
    }
    let unpacked = staging.join("unpacked");
    run_tool(
        "ditto",
        &[
            "-x".as_ref(),
            "-k".as_ref(),
            archive.as_os_str(),
            unpacked.as_os_str(),
        ],
    )
    .await?;
    let new_bundle = unpacked.join("Hull.app");
    let verify = run_tool_output(
        "codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            new_bundle.as_os_str(),
        ],
    )
    .await?;
    if !verify.status.success() {
        return Err(UpdateError::SignatureInvalid(tool_detail(&verify.stderr)));
    }
    let new_identity = signing_identity(&new_bundle).await?;
    if new_identity != signing_identity(running).await? {
        return Err(UpdateError::IdentityMismatch);
    }
    Ok(new_bundle)
}

async fn run_tool_output(
    tool: &'static str,
    args: &[&std::ffi::OsStr],
) -> Result<std::process::Output, UpdateError> {
    tokio::process::Command::new(format!("/usr/bin/{tool}"))
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| UpdateError::Tool {
            tool,
            detail: error.to_string(),
        })
}

async fn run_tool(tool: &'static str, args: &[&std::ffi::OsStr]) -> Result<(), UpdateError> {
    let output = run_tool_output(tool, args).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(UpdateError::Tool {
            tool,
            detail: tool_detail(&output.stderr),
        })
    }
}

fn tool_detail(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .trim()
        .chars()
        .take(TOOL_OUTPUT_LIMIT)
        .collect()
}

/// Identifier and Team ID of a signed bundle; both must be present.
#[derive(Debug, Eq, PartialEq)]
struct SigningIdentity {
    identifier: String,
    team: String,
}

async fn signing_identity(bundle: &Path) -> Result<SigningIdentity, UpdateError> {
    let output = run_tool_output("codesign", &["-dv".as_ref(), bundle.as_os_str()]).await?;
    parse_signing_identity(&String::from_utf8_lossy(&output.stderr)).ok_or_else(|| {
        UpdateError::SignatureInvalid(format!("{} has no signing identity", bundle.display()))
    })
}

fn parse_signing_identity(details: &str) -> Option<SigningIdentity> {
    let field = |key: &str| {
        details
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::to_owned)
            .filter(|value| !value.is_empty() && value != "not set")
    };
    Some(SigningIdentity {
        identifier: field("Identifier=")?,
        team: field("TeamIdentifier=")?,
    })
}

/// The `.app` that contains the running executable.
fn running_bundle() -> Result<PathBuf, UpdateError> {
    let executable =
        std::env::current_exe().map_err(io_error("locate", Path::new("current executable")))?;
    executable
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        .map(Path::to_path_buf)
        .ok_or(UpdateError::NotInBundle)
}

fn backup_path(bundle: &Path) -> Result<PathBuf, UpdateError> {
    let name = bundle.file_name().ok_or(UpdateError::NotInBundle)?;
    let mut backup = name.to_os_string();
    backup.push(BACKUP_SUFFIX);
    Ok(bundle.with_file_name(backup))
}

/// The bundle that was replaced, to relaunch once the old process has exited.
#[derive(Debug)]
pub struct InstalledUpdate {
    bundle: PathBuf,
}

/// Replaces the running bundle with the staged one. The old bundle stays beside it until the
/// next launch calls [`remove_update_leftovers`]. A failed swap restores the original.
///
/// # Errors
/// Returns an error if either rename fails; the original bundle is back in place.
pub fn install_update(staged: StagedUpdate) -> Result<InstalledUpdate, UpdateError> {
    swap_bundle(&staged.bundle, &staged.new_bundle)?;
    Ok(InstalledUpdate {
        bundle: staged.bundle,
    })
}

fn swap_bundle(bundle: &Path, new_bundle: &Path) -> Result<(), UpdateError> {
    let backup = backup_path(bundle)?;
    if backup.exists() {
        std::fs::remove_dir_all(&backup).map_err(io_error("remove", &backup))?;
    }
    std::fs::rename(bundle, &backup).map_err(io_error("move aside", bundle))?;
    if let Err(error) = std::fs::rename(new_bundle, bundle).map_err(io_error("install", bundle)) {
        std::fs::rename(&backup, bundle).map_err(io_error("restore", bundle))?;
        return Err(error);
    }
    Ok(())
}

/// Starts a detached helper that opens the new bundle once this process has exited, so the new
/// Hull gets the data-directory lock. The caller quits right after.
///
/// # Errors
/// Returns an error if the helper cannot be spawned.
pub fn relaunch_after_exit(installed: &InstalledUpdate) -> Result<(), UpdateError> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"while kill -0 "$0" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open "$1""#)
        .arg(std::process::id().to_string())
        .arg(&installed.bundle)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(io_error("relaunch", &installed.bundle))
}

/// Deletes the previous bundle and abandoned staging folders next to the running bundle.
/// Call once at launch; failures are logged because the next launch retries.
pub fn remove_update_leftovers() {
    let Ok(bundle) = running_bundle() else { return };
    let (Some(parent), Ok(backup)) = (bundle.parent(), backup_path(&bundle)) else {
        return;
    };
    if backup.exists()
        && let Err(error) = std::fs::remove_dir_all(&backup)
    {
        tracing::warn!(path = %backup.display(), %error, "could not remove the previous Hull bundle");
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(STAGING_PREFIX)
            && let Err(error) = std::fs::remove_dir_all(entry.path())
        {
            tracing::warn!(path = %entry.path().display(), %error, "could not remove an abandoned update folder");
        }
    }
}

#[cfg(test)]
mod tests;
