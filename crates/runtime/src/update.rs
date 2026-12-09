//! Release discovery on macOS and Windows, and in-place updates on macOS.
//!
//! Discovery accepts platform-specific archive and checksum assets from this repository.
//! On macOS, installation additionally verifies that the archive matches the
//! release’s `SHA256SUMS.txt` and carries a valid signature with the same identifier and
//! Team ID as the running bundle. Any failure removes the staged files and leaves the running
//! app untouched.

use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::{
    cmp::Ordering,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

const RELEASES_URL: &str = "https://api.github.com/repos/drewling/hull/releases?per_page=10";
const DOWNLOAD_PREFIX: &str = "https://github.com/drewling/hull/releases/download/";

/// The only alternate release origin is compiled into local test-support builds.
#[cfg(feature = "test-support")]
fn loopback_release_origin() -> Option<String> {
    let candidate = std::env::var("HULL_WINDOWS_MANAGED_TEST_BASE").ok()?;
    parse_loopback_release_origin(&candidate)
}

#[cfg(feature = "test-support")]
fn parse_loopback_release_origin(candidate: &str) -> Option<String> {
    let url = reqwest::Url::parse(&candidate).ok()?;
    (url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| candidate.trim_end_matches('/').to_owned())
}

#[cfg(all(test, feature = "test-support"))]
#[test]
fn managed_update_test_origin_accepts_only_bare_loopback_http() {
    assert_eq!(
        parse_loopback_release_origin("http://127.0.0.1:43123/"),
        Some("http://127.0.0.1:43123".to_owned())
    );
    for candidate in [
        "https://127.0.0.1:43123",
        "http://localhost:43123",
        "http://127.0.0.1",
        "http://127.0.0.1:43123/other",
        "http://127.0.0.1:43123/?query=1",
        "http://user@127.0.0.1:43123",
        "http://127.0.0.2:43123",
    ] {
        assert_eq!(
            parse_loopback_release_origin(candidate),
            None,
            "{candidate}"
        );
    }
}

fn download_prefix() -> String {
    #[cfg(feature = "test-support")]
    if let Some(origin) = loopback_release_origin() {
        return format!("{origin}/releases/download/");
    }
    DOWNLOAD_PREFIX.to_owned()
}
const TAG_PREFIX: &str = "https://github.com/drewling/hull/releases/tag/";
const RELEASE_LIST_BYTE_LIMIT: usize = 1024 * 1024;
const CHECKSUMS_BYTE_LIMIT: usize = 4096;
const WINDOWS_MANIFEST: &str = "windows-release.json";
const WINDOWS_SIGNATURE: &str = "windows-release.sig";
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
    #[error("automatic Hull updates are unavailable on this platform")]
    UnsupportedPlatform,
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

/// A newer release with an archive for the running platform.
#[derive(Clone, Debug)]
pub struct AvailableUpdate {
    /// Release tag such as `v0.1.0-alpha.6`.
    pub version: String,
    /// Release notes in Markdown.
    pub notes: String,
    /// The release warns that Hull starts with a fresh database.
    pub resets_data: bool,
    platform: UpdatePlatform,
    release_page: String,
    archive_name: String,
    archive_url: String,
    checksums_url: String,
}

impl AvailableUpdate {
    /// Whether this release supports installation and restart from the current app.
    pub fn can_install_in_place(&self) -> bool {
        self.platform == UpdatePlatform::MacArm64
    }

    /// Whether this release carries the managed Windows desktop package.
    pub fn is_windows_release(&self) -> bool {
        self.platform == UpdatePlatform::WindowsX64
    }

    /// The repository release page containing the archive and checksum.
    pub fn release_page(&self) -> &str {
        &self.release_page
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UpdatePlatform {
    MacArm64,
    WindowsX64,
}

impl UpdatePlatform {
    fn current() -> Result<Self, UpdateError> {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Ok(Self::MacArm64)
        } else if cfg!(all(windows, target_arch = "x86_64")) {
            Ok(Self::WindowsX64)
        } else {
            Err(UpdateError::UnsupportedPlatform)
        }
    }

    fn archive_name(self, tag: &str) -> String {
        let platform = match self {
            Self::MacArm64 => "macos-arm64",
            Self::WindowsX64 => "windows-x64",
        };
        format!("Hull-{tag}-{platform}.zip")
    }
}

#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn windows_update_fixture() -> AvailableUpdate {
    synthetic_windows_update("v0.1.0-alpha.6", "- Windows fixture release")
}

#[cfg(all(windows, feature = "test-support"))]
#[doc(hidden)]
pub fn windows_handoff_release() -> AvailableUpdate {
    synthetic_windows_update(
        "v0.1.0-alpha.11",
        "- Windows restart and recovery.\n- Preserve the project, instructions, and data.",
    )
}

#[cfg(feature = "test-support")]
fn synthetic_windows_update(tag: &str, notes: &str) -> AvailableUpdate {
    let platform = UpdatePlatform::WindowsX64;
    let archive_name = platform.archive_name(tag);
    let asset = |name: &str| ReleaseAsset {
        browser_download_url: format!("{DOWNLOAD_PREFIX}{tag}/{name}"),
        name: name.to_owned(),
    };
    select_update(
        "v0.1.0-alpha.5",
        vec![Release {
            tag_name: tag.to_owned(),
            draft: false,
            prerelease: true,
            body: Some(notes.to_owned()),
            assets: vec![
                asset(&archive_name),
                asset("SHA256SUMS.txt"),
                asset(WINDOWS_MANIFEST),
                asset(WINDOWS_SIGNATURE),
            ],
        }],
        platform,
    )
    .unwrap()
    .unwrap()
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
        if !text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        {
            return None;
        }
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
    platform: UpdatePlatform,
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
        let archive_name = platform.archive_name(&release.tag_name);
        let url_of = |name: &str| {
            let expected = format!("{}{}/{name}", download_prefix(), release.tag_name);
            let mut matching = release.assets.iter().filter(|asset| asset.name == name);
            let asset = matching.next()?;
            (asset.browser_download_url == expected && matching.next().is_none())
                .then_some(expected)
        };
        let (Some(archive_url), Some(checksums_url)) =
            (url_of(&archive_name), url_of("SHA256SUMS.txt"))
        else {
            continue;
        };
        if platform == UpdatePlatform::WindowsX64
            && (url_of(WINDOWS_MANIFEST).is_none() || url_of(WINDOWS_SIGNATURE).is_none())
        {
            continue;
        }
        let notes = release.body.unwrap_or_default();
        let update = AvailableUpdate {
            release_page: format!("{TAG_PREFIX}{}", release.tag_name),
            version: release.tag_name,
            resets_data: notes_reset_data(&notes),
            notes,
            platform,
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
    let platform = UpdatePlatform::current()?;
    let client = client()?;
    #[cfg(feature = "test-support")]
    let releases_url = loopback_release_origin()
        .map(|origin| format!("{origin}/releases.json"))
        .unwrap_or_else(|| RELEASES_URL.to_owned());
    #[cfg(not(feature = "test-support"))]
    let releases_url = RELEASES_URL.to_owned();
    let update = check_release_list(&client, &releases_url, current, platform).await?;
    #[cfg(windows)]
    if let (Some(windows), Some(pin)) = (&update, option_env!("HULL_WINDOWS_UPDATE_PUBLIC_KEY")) {
        let base = format!("{}{}/", download_prefix(), windows.version);
        verify_windows_release(
            &client,
            windows,
            &base,
            &windows_manifest::publisher_pin(pin)?,
        )
        .await?;
    }
    Ok(update)
}

async fn check_release_list(
    client: &reqwest::Client,
    releases_url: &str,
    current: &str,
    platform: UpdatePlatform,
) -> Result<Option<AvailableUpdate>, UpdateError> {
    let body = tokio::time::timeout(
        REQUEST_TIMEOUT,
        get_bounded(client, releases_url, RELEASE_LIST_BYTE_LIMIT),
    )
    .await
    .map_err(|_| UpdateError::Response("the request timed out"))??;
    let releases = serde_json::from_slice(&body)
        .map_err(|_| UpdateError::Response("the release list is not valid"))?;
    select_update(current, releases, platform)
}

#[cfg(windows)]
async fn verify_windows_release(
    client: &reqwest::Client,
    update: &AvailableUpdate,
    base: &str,
    publisher_pin: &[u8; 32],
) -> Result<windows_manifest::ReleaseManifest, UpdateError> {
    use windows_manifest::{MANIFEST_LIMIT, ReleaseManifest, SIGNATURE_BYTES};

    let manifest_url = format!("{base}{WINDOWS_MANIFEST}");
    let signature_url = format!("{base}{WINDOWS_SIGNATURE}");
    let (manifest, signature, checksums) = tokio::time::timeout(REQUEST_TIMEOUT, async {
        tokio::try_join!(
            get_bounded(client, &manifest_url, MANIFEST_LIMIT),
            get_bounded(client, &signature_url, SIGNATURE_BYTES),
            get_bounded(client, &update.checksums_url, CHECKSUMS_BYTE_LIMIT),
        )
    })
    .await
    .map_err(|_| UpdateError::Response("the request timed out"))??;
    let manifest = ReleaseManifest::verify(&manifest, &signature, publisher_pin, &update.version)?;
    let published = checksum_for(&String::from_utf8_lossy(&checksums), &update.archive_name);
    if published.as_deref() != Some(manifest.sha256.as_str()) {
        return Err(UpdateError::ChecksumMismatch);
    }
    Ok(manifest)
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
    if !cfg!(target_os = "macos") || !update.can_install_in_place() {
        return Err(UpdateError::UnsupportedPlatform);
    }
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
    let mut file = std::fs::File::create_new(path).map_err(io_error("create", path))?;
    download_archive_to(client, url, &mut file, path, progress, None).await
}

async fn download_archive_to(
    client: &reqwest::Client,
    url: &str,
    file: &mut std::fs::File,
    location: &Path,
    progress: &watch::Sender<DownloadProgress>,
    expected_size: Option<u64>,
) -> Result<String, UpdateError> {
    let response = get(client, url).await?;
    let total = response.content_length();
    let limit = expected_size.unwrap_or(ARCHIVE_BYTE_LIMIT);
    if let (Some(expected), Some(reported)) = (expected_size, total)
        && reported != expected
    {
        return Err(UpdateError::ChecksumMismatch);
    }
    if total.is_some_and(|length| length > limit) {
        return Err(UpdateError::TooLarge { limit });
    }
    let total = expected_size.or(total);
    let mut hasher = Sha256::new();
    let mut written = 0_u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        written = written.saturating_add(chunk.len() as u64);
        if written > limit {
            return Err(UpdateError::TooLarge { limit });
        }
        progress.send_replace(DownloadProgress {
            received: written,
            total,
        });
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(io_error("write update archive", location))?;
    }
    if expected_size.is_some_and(|expected| written != expected) {
        return Err(UpdateError::ChecksumMismatch);
    }
    file.flush()
        .map_err(io_error("flush update archive", location))?;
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

#[cfg(target_os = "macos")]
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

#[cfg(not(target_os = "macos"))]
fn swap_bundle(_bundle: &Path, _new_bundle: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::UnsupportedPlatform)
}

/// Starts a detached helper that opens `bundle` once this process has exited, so the new Hull
/// gets the data-directory lock. The caller quits right after. When armed before an atomic
/// exchange, the fixed path opens either the new bundle or the untouched old one.
///
/// # Errors
/// Returns an error if the helper cannot be spawned.
#[cfg(target_os = "macos")]
pub fn relaunch_after_exit(bundle: &Path) -> Result<(), UpdateError> {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(r#"pid=$0; bundle=$1; cwd=$2; shift 2; while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done; cd "$cwd" || exit; exec "$bundle/Contents/MacOS/hull-app" "$@""#)
        .arg(std::process::id().to_string())
        .arg(bundle)
        .arg(std::env::current_dir().map_err(io_error("read", Path::new("current directory")))?)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command.args(std::env::args_os().skip(1));
    command
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(io_error("relaunch", bundle))
}

/// Returns an error when the bundle updater is unavailable on the host.
///
/// # Errors
/// Returns [`UpdateError::UnsupportedPlatform`] before spawning a helper.
#[cfg(not(target_os = "macos"))]
pub fn relaunch_after_exit(_bundle: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::UnsupportedPlatform)
}

#[cfg(windows)]
mod windows_archive;
#[cfg(windows)]
mod windows_managed_install;
#[cfg(windows)]
mod windows_manifest;
#[cfg(windows)]
mod windows_stage;
#[cfg(windows)]
pub use windows_managed_install::install_managed_windows_layout;
#[cfg(windows)]
pub use windows_stage::{StagedWindowsUpdate, stage_windows_update};

#[cfg(windows)]
#[doc(hidden)]
pub mod windows_transaction;

#[cfg(test)]
mod tests;
