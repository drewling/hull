use crate::fixtures::{AppScreen, AppSnapshot, fixture_snapshot_with_seat_count};
use crate::provider_usage::{ProviderUsage, UsageWindow};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};

const DEFAULT_SEAT_COUNT: usize = 12;
const MAX_FIXTURE_SEATS: usize = 1_000;

#[derive(Clone)]
pub struct AppLaunch {
    pub data_dir: Option<PathBuf>,
    pub fixture: Option<AppSnapshot>,
    pub provider_usage_fixture: Option<ProviderUsageFixture>,
    pub capture_decision: Option<hull_core::DecisionId>,
    pub capture_answered: bool,
    pub capture_retry_proposal: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaunchMode {
    #[default]
    App,
    Loader2Demo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderUsageFixture {
    Warning80,
    Error95,
}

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
    #[cfg(test)]
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        Self::parse_with_mode(args).map(|(launch, _)| launch)
    }

    pub fn parse_with_mode(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<(Self, LaunchMode), String> {
        let mut args = args.into_iter();
        let mut fixture = None;
        let mut provider_usage_fixture = None;
        let mut capture_decision = None;
        let mut capture_answered = false;
        let mut capture_retry_proposal = false;
        let mut seat_count = None;
        let mut data_dir = None;
        let mut mode = LaunchMode::App;

        while let Some(argument) = args.next() {
            let argument = argument
                .into_string()
                .map_err(|_| "Command-line options must be valid UTF-8".to_owned())?;
            match argument.as_str() {
                "--demo-loader-2" => mode = LaunchMode::Loader2Demo,
                "--capture-fixture" => {
                    let state = next_value(&mut args, "--capture-fixture")?;
                    fixture = Some(parse_screen(&state)?);
                }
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
                "--seat-count" => {
                    let count = next_value(&mut args, "--seat-count")?
                        .parse::<usize>()
                        .map_err(|_| "--seat-count must be an integer from 1 to 1000".to_owned())?;
                    if !(1..=MAX_FIXTURE_SEATS).contains(&count) {
                        return Err("--seat-count must be from 1 to 1000".to_owned());
                    }
                    seat_count = Some(count);
                }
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

        if fixture.is_none() && seat_count.is_some() {
            return Err("--seat-count requires --capture-fixture".to_owned());
        }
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
        if let Some(data_dir) = &data_dir {
            validate_scratch_dir(
                data_dir,
                fixture.is_some() || mode == LaunchMode::Loader2Demo,
            )?;
        }
        if fixture.is_some() && data_dir.is_none() {
            return Err("--capture-fixture requires --data-dir".to_owned());
        }
        if mode == LaunchMode::Loader2Demo && data_dir.is_none() {
            return Err("--demo-loader-2 requires an isolated --data-dir".to_owned());
        }
        if mode == LaunchMode::Loader2Demo && fixture.is_some() {
            return Err("--demo-loader-2 cannot be combined with --capture-fixture".to_owned());
        }

        let fixture = fixture.map(|screen| {
            fixture_snapshot_with_seat_count(screen, seat_count.unwrap_or(DEFAULT_SEAT_COUNT))
        });
        Ok((
            Self {
                data_dir,
                fixture,
                provider_usage_fixture,
                capture_decision,
                capture_answered,
                capture_retry_proposal,
            },
            mode,
        ))
    }
}

fn next_value(args: &mut impl Iterator<Item = OsString>, option: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{option} requires a value"))?
        .into_string()
        .map_err(|_| format!("{option} value must be valid UTF-8"))
}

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
    "Usage: hull [--data-dir PATH] [--demo-loader-2] [--capture-decision UUID] [--capture-answered] [--capture-retry-proposal] [--capture-fixture populated|disconnected|no-project|no-seats|loading|error] [--capture-usage-fixture 80|95] [--seat-count 1..1000]"
}

#[cfg(test)]
mod tests {
    use super::{AppLaunch, LaunchMode};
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
    fn fixture_options_validate_state_count_and_data_dir() {
        assert!(parse(&["--capture-fixture", "loading"]).is_err());
        assert!(parse(&["--seat-count", "12"]).is_err());
        assert!(parse(&["--capture-fixture", "missing", "--data-dir", "."]).is_err());
        assert!(
            parse(&[
                "--capture-fixture",
                "populated",
                "--seat-count",
                "1001",
                "--data-dir",
                ".",
            ])
            .is_err()
        );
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
    fn loader_demo_requires_a_separate_existing_scratch_directory() {
        assert!(AppLaunch::parse_with_mode([OsString::from("--demo-loader-2")]).is_err());

        let scratch = std::env::temp_dir().join(format!("hull-loader-demo-{}", Uuid::now_v7()));
        fs::create_dir_all(&scratch).expect("create demo scratch directory");
        let (launch, mode) = AppLaunch::parse_with_mode([
            OsString::from("--demo-loader-2"),
            OsString::from("--data-dir"),
            OsString::from(&scratch),
        ])
        .expect("isolated demo launch");
        assert_eq!(mode, LaunchMode::Loader2Demo);
        assert_eq!(launch.data_dir, Some(scratch.clone()));
        assert!(launch.fixture.is_none());

        let conflict = AppLaunch::parse_with_mode([
            OsString::from("--demo-loader-2"),
            OsString::from("--capture-fixture"),
            OsString::from("populated"),
            OsString::from("--data-dir"),
            OsString::from(&scratch),
        ]);
        assert!(conflict.is_err());
        fs::remove_dir_all(scratch).expect("remove demo scratch directory");
    }

    #[test]
    fn loader_demo_rejects_owner_application_support_as_its_data_dir() {
        let home = std::env::var_os("HOME").expect("HOME exists");
        let owner_data = PathBuf::from(home)
            .join("Library/Application Support/Hull")
            .join("demo");
        assert!(
            AppLaunch::parse_with_mode([
                OsString::from("--demo-loader-2"),
                OsString::from("--data-dir"),
                OsString::from(owner_data),
            ])
            .is_err()
        );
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
