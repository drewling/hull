//! In-place updates from GitHub Releases.
//!
//! Trust model: the archive comes over TLS from this repository's release, must match the
//! release's `SHA256SUMS.txt`, and must carry a valid signature with the same identifier and
//! Team ID as the running bundle. Any failure removes the staged files and leaves the running
//! app untouched.

use futures_util::StreamExt;
use hull_core::ContentHash;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

const RELEASES_URL: &str = "https://api.github.com/repos/drewling/hull/releases";
const RELEASES_PER_PAGE: usize = 30;
const RELEASES_MAX_PAGES: usize = 10;
const DOWNLOAD_PREFIX: &str = "https://github.com/drewling/hull/releases/download/";
const RELEASE_LIST_BYTE_LIMIT: usize = 1024 * 1024;
const CHECKSUMS_BYTE_LIMIT: usize = 4096;
const ARCHIVE_BYTE_LIMIT: u64 = 512 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const STAGING_PREFIX: &str = ".Hull-update-";
const TOOL_OUTPUT_LIMIT: usize = 300;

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
    #[error(
        "Hull is running from a temporary read-only location. Move Hull to Applications and open it again."
    )]
    Translocated,
    #[error("`{version}` is not a Hull version")]
    InvalidVersion { version: String },
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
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
    /// Notes of every release this update installs, newest first.
    pub notes: Vec<VersionNotes>,
    /// Any of those releases warns that Hull starts with a fresh database.
    pub resets_data: bool,
    archive_name: String,
    archive_url: String,
    checksums_url: String,
}

/// One release's notes in Markdown.
#[derive(Clone, Debug)]
pub struct VersionNotes {
    pub version: String,
    pub notes: String,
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

fn parse_version(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// The newest non-draft release newer than `current` that has a downloadable archive, with the
/// notes of every newer release up to it. Stable builds ignore prereleases.
fn select_update(
    current: &str,
    releases: Vec<Release>,
) -> Result<Option<AvailableUpdate>, UpdateError> {
    let current = parse_version(current).ok_or_else(|| UpdateError::InvalidVersion {
        version: current.to_owned(),
    })?;
    let mut newer: Vec<(semver::Version, Release)> = releases
        .into_iter()
        .filter_map(|release| Some((parse_version(&release.tag_name)?, release)))
        .filter(|(version, release)| {
            !release.draft
                && *version > current
                && (!current.pre.is_empty() || !(release.prerelease || !version.pre.is_empty()))
        })
        .collect();
    newer.sort_by(|a, b| b.0.cmp(&a.0));
    let archive_of = |release: &Release| {
        let archive_name = format!("Hull-{}-macos-arm64.zip", release.tag_name);
        let url_of = |name: &str| {
            release
                .assets
                .iter()
                .find(|asset| asset.name == name)
                .map(|asset| asset.browser_download_url.clone())
                .filter(|url| url.starts_with(DOWNLOAD_PREFIX))
        };
        Some((
            archive_name.clone(),
            url_of(&archive_name)?,
            url_of("SHA256SUMS.txt")?,
        ))
    };
    let Some((target, (archive_name, archive_url, checksums_url))) = newer
        .iter()
        .enumerate()
        .find_map(|(index, (_, release))| Some((index, archive_of(release)?)))
    else {
        return Ok(None);
    };
    let version = newer[target].1.tag_name.clone();
    let notes: Vec<VersionNotes> = newer
        .into_iter()
        .skip(target)
        .map(|(_, release)| VersionNotes {
            version: release.tag_name,
            notes: release.body.unwrap_or_default(),
        })
        .collect();
    Ok(Some(AvailableUpdate {
        version,
        resets_data: notes.iter().any(|entry| notes_reset_data(&entry.notes)),
        notes,
        archive_name,
        archive_url,
        checksums_url,
    }))
}

/// Historical reset releases say explicitly that they start with a fresh database.
fn notes_reset_data(notes: &str) -> bool {
    let mut lines = notes.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line.eq_ignore_ascii_case("> [!IMPORTANT]") {
            let block: Vec<&str> = lines
                .by_ref()
                .take_while(|line| line.starts_with('>'))
                .collect();
            if block.iter().any(|line| {
                line.to_ascii_lowercase().contains("fresh database")
                    || line.to_ascii_lowercase().contains("reset your database")
            }) {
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
/// Pages through the release list until it reaches the installed version, so the notes cover
/// every release in between however many there are.
///
/// # Errors
/// Returns an error if GitHub is unreachable, answers unexpectedly, or `current` is not a version.
pub async fn check_for_update(current: &str) -> Result<Option<AvailableUpdate>, UpdateError> {
    let installed = parse_version(current).ok_or_else(|| UpdateError::InvalidVersion {
        version: current.to_owned(),
    })?;
    let client = client()?;
    let mut releases = Vec::new();
    for page in 1..=RELEASES_MAX_PAGES {
        let url = format!("{RELEASES_URL}?per_page={RELEASES_PER_PAGE}&page={page}");
        let body = tokio::time::timeout(
            REQUEST_TIMEOUT,
            get_bounded(&client, &url, RELEASE_LIST_BYTE_LIMIT),
        )
        .await
        .map_err(|_| UpdateError::Response("the request timed out"))??;
        let batch: Vec<Release> = serde_json::from_slice(&body)
            .map_err(|_| UpdateError::Response("the release list is not valid"))?;
        let last_page = batch.len() < RELEASES_PER_PAGE
            || batch
                .iter()
                .any(|release| parse_version(&release.tag_name).is_some_and(|v| v <= installed));
        releases.extend(batch);
        if last_page {
            break;
        }
    }
    select_update(current, releases)
}

/// A verified new bundle waiting beside the running one. Dropping it deletes the staged files.
#[derive(Debug)]
pub struct StagedUpdate {
    _staging: tempfile::TempDir,
    new_bundle: PathBuf,
    bundle: PathBuf,
}

impl StagedUpdate {
    /// The running bundle that will be atomically exchanged with this update.
    pub fn bundle(&self) -> &Path {
        &self.bundle
    }
}

/// Downloads and verifies an update, staging it on the same volume as the running bundle.
///
/// # Errors
/// Returns an error if the download, checksum, signature or identity check fails, or Hull is not
/// running from a writable app bundle. Nothing is left behind and the running app is untouched.
pub async fn download_update(
    update: &AvailableUpdate,
    progress: &watch::Sender<DownloadProgress>,
) -> Result<StagedUpdate, UpdateError> {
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
        download_archive(&client, &update.archive_url, &archive, progress),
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

/// How much of the update archive has arrived; `total` is `None` when the server did not say.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: Option<u64>,
}

/// Streams the archive to `path` and returns its SHA-256.
async fn download_archive(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    progress: &watch::Sender<DownloadProgress>,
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
    let total = response.content_length();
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
        progress.send_replace(DownloadProgress {
            received: written,
            total,
        });
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(io_error("write", path))?;
    }
    file.flush().map_err(io_error("write", path))?;
    Ok(ContentHash::from_sha256_digest(hasher.finalize().into())
        .as_str()
        .to_owned())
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
    bundle_of(&executable)
}

fn bundle_of(executable: &Path) -> Result<PathBuf, UpdateError> {
    let bundle = executable
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        .ok_or(UpdateError::NotInBundle)?;
    // macOS runs a quarantined app from a read-only copy; updating that copy would not stick.
    if bundle
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Err(UpdateError::Translocated);
    }
    Ok(bundle.to_path_buf())
}

/// Atomically exchanges the running bundle with the verified staged bundle. The staging
/// directory owns the previous bundle and removes it after the exchange succeeds.
///
/// # Errors
/// Returns an error if either rename fails; the original bundle is back in place.
pub fn install_update(staged: StagedUpdate) -> Result<(), UpdateError> {
    swap_bundle(&staged.bundle, &staged.new_bundle)
}

fn swap_bundle(bundle: &Path, new_bundle: &Path) -> Result<(), UpdateError> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = bundle.to_path_buf();
    let bundle = CString::new(bundle.as_os_str().as_bytes())
        .map_err(|_| UpdateError::Response("the running bundle path contains a NUL byte"))?;
    let new_bundle = CString::new(new_bundle.as_os_str().as_bytes())
        .map_err(|_| UpdateError::Response("the staged bundle path contains a NUL byte"))?;
    // SAFETY: Both C strings are NUL-terminated paths and renamex_np does not retain them.
    let result =
        unsafe { libc::renamex_np(bundle.as_ptr(), new_bundle.as_ptr(), libc::RENAME_SWAP) };
    if result == 0 {
        Ok(())
    } else {
        Err(UpdateError::Io {
            action: "exchange",
            path,
            source: std::io::Error::last_os_error(),
        })
    }
}

/// Starts a detached helper that opens `bundle` once this process has exited, so the new Hull
/// gets the data-directory lock. The caller quits right after. When armed before an atomic
/// exchange, the fixed path opens either the new bundle or the untouched old one. It opens through
/// macOS, as from the Dock, so the bundle's `LSEnvironment` applies.
///
/// # Errors
/// Returns an error if the helper cannot be spawned.
pub fn relaunch_after_exit(bundle: &Path) -> Result<(), UpdateError> {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(r#"pid=$0; bundle=$1; shift; while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open -n "$bundle" --args "$@""#)
        .arg(std::process::id().to_string())
        .arg(bundle)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // An app macOS opens starts in `/`, so a relative `--data-dir` has to be made absolute here.
    let mut is_path = false;
    for argument in std::env::args_os().skip(1) {
        if is_path {
            command.arg(std::path::absolute(&argument).map_err(io_error("read", bundle))?);
        } else {
            command.arg(&argument);
        }
        is_path = argument == "--data-dir";
    }
    command
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(io_error("relaunch", bundle))
}

#[cfg(test)]
mod tests;
