#[cfg(any(test, feature = "offscreen-capture"))]
use crate::fixtures::AppSnapshot;
#[cfg(any(test, feature = "offscreen-capture"))]
use crate::{
    fixtures::{AppScreen, fixture_snapshot},
    provider_usage::{ProviderUsage, UsageWindow},
};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone)]
pub struct AppLaunch {
    pub data_dir: Option<PathBuf>,
    #[cfg(any(test, feature = "offscreen-capture"))]
    pub fixture: Option<AppSnapshot>,
    #[cfg(any(test, feature = "offscreen-capture"))]
    pub provider_usage_fixture: Option<ProviderUsageFixture>,
    pub capture_decision: Option<hull_core::DecisionId>,
    pub capture_answered: bool,
    pub capture_retry_proposal: bool,
}

#[cfg(any(test, feature = "offscreen-capture"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderUsageFixture {
    Warning80,
    Error95,
}

#[cfg(any(test, feature = "offscreen-capture"))]
impl ProviderUsageFixture {
    #[must_use]
    pub fn providers(self) -> Vec<ProviderUsage> {
        let used_fraction = match self {
            Self::Warning80 => 0.80,
            Self::Error95 => 0.95,
        };
        vec![ProviderUsage {
            id: "capture-fixture".to_owned(),
            name: "Fixture".to_owned(),
            used_fraction: Some(used_fraction),
            windows: vec![UsageWindow {
                label: "Observed window".to_owned(),
                used_fraction: Some(used_fraction),
                resets_at_unix_seconds: None,
            }],
            plan_name: None,
        }]
    }
}

impl AppLaunch {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        #[cfg(any(test, feature = "offscreen-capture"))]
        let mut fixture = None;
        #[cfg(any(test, feature = "offscreen-capture"))]
        let mut provider_usage_fixture = None;
        let mut capture_decision = None;
        let mut capture_answered = false;
        let mut capture_retry_proposal = false;
        let mut data_dir = None;

        while let Some(argument) = args.next() {
            let argument = argument
                .into_string()
                .map_err(|_| "Command-line options must be valid UTF-8".to_owned())?;
            match argument.as_str() {
                #[cfg(any(test, feature = "offscreen-capture"))]
                "--capture-fixture" => {
                    let state = next_value(&mut args, "--capture-fixture")?;
                    fixture = Some(parse_screen(&state)?);
                }
                #[cfg(any(test, feature = "offscreen-capture"))]
                "--capture-usage-fixture" => {
                    let state = next_value(&mut args, "--capture-usage-fixture")?;
                    provider_usage_fixture = Some(parse_provider_usage_fixture(&state)?);
                }
                "--capture-decision" => {
                    let value = next_value(&mut args, "--capture-decision")?;
                    let id = uuid::Uuid::parse_str(&value)
                        .map_err(|_| "--capture-decision must be a decision UUID".to_owned())?;
                    capture_decision = Some(hull_core::DecisionId::from_uuid(id));
                }
                "--capture-answered" => capture_answered = true,
                "--capture-retry-proposal" => capture_retry_proposal = true,
                "--data-dir" => {
                    if data_dir.is_some() {
                        return Err("--data-dir may be specified only once".to_owned());
                    }
                    let path = next_value(&mut args, "--data-dir")?;
                    if path.is_empty() {
                        return Err("--data-dir must not be empty".to_owned());
                    }
                    data_dir = Some(PathBuf::from(path));
                }
                "--help" | "-h" => return Err(usage().to_owned()),
                value if value.starts_with("-psn_") => {}
                _ => return Err(format!("unknown argument: {argument}\n{}", usage())),
            }
        }

        #[cfg(any(test, feature = "offscreen-capture"))]
        if fixture.is_none() && provider_usage_fixture.is_some() {
            return Err("--capture-usage-fixture requires --capture-fixture".to_owned());
        }
        if capture_decision.is_some() && data_dir.is_none() {
            return Err("--capture-decision requires --data-dir".to_owned());
        }
        if capture_answered && capture_decision.is_none() {
            return Err("--capture-answered requires --capture-decision".to_owned());
        }
        if capture_retry_proposal && capture_decision.is_none() {
            return Err("--capture-retry-proposal requires --capture-decision".to_owned());
        }
        #[cfg(any(test, feature = "offscreen-capture"))]
        let fixture_mode = fixture.is_some();
        #[cfg(not(any(test, feature = "offscreen-capture")))]
        let fixture_mode = false;
        if let Some(data_dir) = &data_dir {
            validate_scratch_dir(data_dir, fixture_mode)?;
        }
        if fixture_mode && data_dir.is_none() {
            return Err("--capture-fixture requires --data-dir".to_owned());
        }
        #[cfg(feature = "footprint-proof")]
        if let Some(socket) = footprint_proof_socket_from_environment() {
            if fixture_mode {
                return Err("footprint proof cannot be combined with --capture-fixture".to_owned());
            }
            let data_dir = data_dir
                .as_deref()
                .ok_or_else(|| "footprint proof requires --data-dir".to_owned())?;
            validate_footprint_proof_paths(&socket, data_dir)?;
        }
        #[cfg(any(test, feature = "offscreen-capture"))]
        let fixture = fixture.map(fixture_snapshot);
        Ok(Self {
            data_dir,
            #[cfg(any(test, feature = "offscreen-capture"))]
            fixture,
            #[cfg(any(test, feature = "offscreen-capture"))]
            provider_usage_fixture,
            capture_decision,
            capture_answered,
            capture_retry_proposal,
        })
    }
}

fn next_value(args: &mut impl Iterator<Item = OsString>, option: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{option} requires a value"))?
        .into_string()
        .map_err(|_| format!("{option} value must be valid UTF-8"))
}

#[cfg(any(test, feature = "offscreen-capture"))]
fn parse_screen(value: &str) -> Result<AppScreen, String> {
    match value {
        "populated" => Ok(AppScreen::Populated),
        "disconnected" => Ok(AppScreen::Disconnected),
        "no-project" => Ok(AppScreen::NoProject),
        "no-seats" => Ok(AppScreen::NoSeats),
        "loading" => Ok(AppScreen::Loading),
        "error" => Ok(AppScreen::LoadError),
        _ => Err(format!("invalid --capture-fixture state: {value}")),
    }
}

#[cfg(any(test, feature = "offscreen-capture"))]
fn parse_provider_usage_fixture(value: &str) -> Result<ProviderUsageFixture, String> {
    match value {
        "80" => Ok(ProviderUsageFixture::Warning80),
        "95" => Ok(ProviderUsageFixture::Error95),
        _ => Err(format!(
            "invalid --capture-usage-fixture state: {value} (expected 80 or 95)"
        )),
    }
}

fn validate_scratch_dir(path: &Path, fixture_mode: bool) -> Result<(), String> {
    let resolved = resolve_path(path)?;
    let owner_data = resolve_path(&owner_data_dir()?)?;
    if paths_overlap(&resolved, &owner_data) {
        return Err("--data-dir must not overlap Application Support/Hull".to_owned());
    }
    if fixture_mode && !resolved.is_dir() {
        return Err("capture --data-dir must be an existing scratch directory".to_owned());
    }
    Ok(())
}

fn owner_data_dir() -> Result<PathBuf, String> {
    let home = env::var_os("HOME").ok_or_else(|| "Home directory is unavailable".to_owned())?;
    Ok(PathBuf::from(home).join("Library/Application Support/Hull"))
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn resolve_path(path: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map_err(|_| "Current directory is unavailable".to_owned())?
            .join(path)
    };
    let mut lexical = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other.as_os_str()),
        }
    }

    let mut ancestor = lexical.clone();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        let name = ancestor
            .file_name()
            .ok_or_else(|| "--data-dir path cannot be resolved".to_owned())?
            .to_os_string();
        suffix.push(name);
        if !ancestor.pop() {
            return Err("--data-dir path cannot be resolved".to_owned());
        }
    }
    let mut resolved =
        fs::canonicalize(ancestor).map_err(|_| "--data-dir path cannot be resolved".to_owned())?;
    for component in suffix.into_iter().rev() {
        resolved.push(component);
    }
    Ok(resolved)
}

pub fn usage() -> &'static str {
    #[cfg(any(test, feature = "offscreen-capture"))]
    {
        "Usage: hull [--data-dir PATH] [--capture-decision UUID] [--capture-answered] [--capture-retry-proposal] [--capture-fixture populated|disconnected|no-project|no-seats|loading|error] [--capture-usage-fixture 80|95]"
    }
    #[cfg(not(any(test, feature = "offscreen-capture")))]
    {
        "Usage: hull [--data-dir PATH] [--capture-decision UUID] [--capture-answered] [--capture-retry-proposal]"
    }
}

#[cfg(feature = "footprint-proof")]
pub(crate) fn footprint_proof_socket_from_environment() -> Option<PathBuf> {
    env::var_os("HULL_FOOTPRINT_PROOF_SOCKET").map(PathBuf::from)
}

#[cfg(feature = "footprint-proof")]
fn validate_footprint_proof_paths(socket: &Path, data_dir: &Path) -> Result<(), String> {
    let home = env::var_os("HOME").ok_or_else(|| "Home directory is unavailable".to_owned())?;
    let scratch = env::var_os("JCODE_SCRATCH_DIR")
        .map_or_else(|| PathBuf::from(home).join(".jcode/scratch"), PathBuf::from);
    let resolved_scratch = resolve_path(&scratch)?;
    let resolved_data = resolve_path(data_dir)?;
    let resolved_socket = resolve_path(socket)?;
    if !resolved_data.starts_with(&resolved_scratch) || resolved_data == resolved_scratch {
        return Err("footprint proof data must be inside the Jcode scratch directory".to_owned());
    }
    if !resolved_socket.starts_with(&resolved_data) || resolved_socket == resolved_data {
        return Err("footprint proof socket must be inside its data directory".to_owned());
    }
    if resolved_socket.exists() {
        return Err("footprint proof socket path already exists".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::AppLaunch;
    use crate::fixtures::AppScreen;
    use std::{ffi::OsString, fs, path::PathBuf};
    use uuid::Uuid;

    fn parse(args: &[&str]) -> Result<AppLaunch, String> {
        AppLaunch::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn capture_fixture_requires_an_existing_isolated_data_dir_and_defaults_to_twelve() {
        let scratch = std::env::temp_dir().join(format!("hull-capture-{}", Uuid::now_v7()));
        fs::create_dir_all(&scratch).expect("create test scratch directory");
        let launch = parse(&[
            "--capture-fixture",
            "populated",
            "--data-dir",
            scratch.to_str().expect("UTF-8 temp path"),
        ])
        .expect("valid fixture launch");
        let snapshot = launch.fixture.expect("fixture snapshot");
        assert_eq!(snapshot.seats.len(), 12);
        assert_eq!(snapshot.screen, AppScreen::Populated);
        fs::remove_dir_all(scratch).expect("remove test scratch directory");
    }

    #[test]
    fn fixture_options_validate_state_and_data_dir() {
        assert!(parse(&["--capture-fixture", "loading"]).is_err());
        assert!(parse(&["--capture-fixture", "missing", "--data-dir", "."]).is_err());
    }

    #[test]
    fn explicit_runtime_data_dir_is_preserved_without_fixture_mode() {
        let path = PathBuf::from("target/u2b-scratch-runtime");
        let launch = parse(&["--data-dir", "target/u2b-scratch-runtime"])
            .expect("explicit Runtime data directory");
        assert!(launch.fixture.is_none());
        assert_eq!(launch.data_dir, Some(path));
    }

    #[test]
    fn proposal_capture_requires_runtime_data_and_targets_the_requested_decision() {
        let id = Uuid::now_v7();
        assert!(parse(&["--capture-decision", &id.to_string()]).is_err());
        assert!(parse(&["--capture-answered"]).is_err());
        assert!(parse(&["--capture-retry-proposal"]).is_err());
        let launch = parse(&[
            "--capture-decision",
            &id.to_string(),
            "--capture-answered",
            "--capture-retry-proposal",
            "--data-dir",
            ".",
        ])
        .expect("capture selection with Runtime data directory");
        assert_eq!(
            launch.capture_decision,
            Some(hull_core::DecisionId::from_uuid(id))
        );
        assert!(launch.capture_answered);
        assert!(launch.capture_retry_proposal);
    }

    #[test]
    fn provider_usage_fixture_is_capture_only_and_preserves_threshold_values() {
        let scratch = std::env::temp_dir().join(format!("hull-usage-capture-{}", Uuid::now_v7()));
        fs::create_dir_all(&scratch).expect("create test scratch directory");
        let data_dir = scratch.to_str().expect("UTF-8 temp path");
        assert_eq!(
            parse(&["--capture-usage-fixture", "80", "--data-dir", data_dir])
                .err()
                .expect("usage fixture requires a visual fixture"),
            "--capture-usage-fixture requires --capture-fixture"
        );
        for (state, expected) in [("80", 0.80), ("95", 0.95)] {
            let launch = parse(&[
                "--capture-fixture",
                "populated",
                "--capture-usage-fixture",
                state,
                "--data-dir",
                data_dir,
            ])
            .expect("valid capture-only usage fixture");
            assert_eq!(
                launch
                    .provider_usage_fixture
                    .expect("requested usage fixture")
                    .providers()[0]
                    .used_fraction,
                Some(expected)
            );
        }
        fs::remove_dir_all(scratch).expect("remove test scratch directory");
    }

    #[test]
    fn data_dir_inside_owner_application_support_is_refused() {
        let home = std::env::var_os("HOME").expect("HOME exists");
        let owner_data = PathBuf::from(home).join("Library/Application Support/Hull");
        let child = owner_data.join("capture");
        assert!(
            parse(&[
                "--capture-fixture",
                "error",
                "--data-dir",
                child.to_str().expect("UTF-8 owner path"),
            ])
            .is_err()
        );
    }
}
