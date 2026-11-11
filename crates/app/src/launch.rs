#[cfg(any(test, feature = "offscreen-capture"))]
use crate::view_model::SeatRoster;
#[cfg(any(test, feature = "offscreen-capture"))]
use crate::view_model::{CaptureState, fixture_snapshot};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone)]
pub struct AppLaunch {
    pub data_dir: Option<PathBuf>,
    pub shell_path: Option<PathBuf>,
    pub inherited_shell_environment: Vec<(OsString, OsString)>,
    #[cfg(any(test, feature = "offscreen-capture"))]
    pub fixture: Option<SeatRoster>,
}

impl AppLaunch {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        #[cfg(any(test, feature = "offscreen-capture"))]
        let mut fixture = None;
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
        let fixture_mode = fixture.is_some();
        #[cfg(not(any(test, feature = "offscreen-capture")))]
        let fixture_mode = false;
        if let Some(data_dir) = &data_dir {
            validate_scratch_dir(data_dir, fixture_mode)?;
        }
        if fixture_mode && data_dir.is_none() {
            return Err("--capture-fixture requires --data-dir".to_owned());
        }
        #[cfg(any(test, feature = "offscreen-capture"))]
        let fixture = fixture.map(fixture_snapshot);
        Ok(Self {
            data_dir,
            shell_path: None,
            inherited_shell_environment: Vec::new(),
            #[cfg(any(test, feature = "offscreen-capture"))]
            fixture,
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
fn parse_screen(value: &str) -> Result<CaptureState, String> {
    match value {
        "populated" => Ok(CaptureState::Populated),
        "no-project" => Ok(CaptureState::NoProject),
        "no-seats" => Ok(CaptureState::NoSeats),
        "loading" => Ok(CaptureState::Loading),
        "error" => Ok(CaptureState::LoadError),
        _ => Err(format!("invalid --capture-fixture state: {value}")),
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

pub(crate) fn owner_data_dir() -> Result<PathBuf, String> {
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
        "Usage: hull [--data-dir PATH] [--capture-fixture populated|no-project|no-seats|loading|error]"
    }
    #[cfg(not(any(test, feature = "offscreen-capture")))]
    {
        "Usage: hull [--data-dir PATH]"
    }
}

#[cfg(test)]
mod tests {
    use super::AppLaunch;
    use std::{ffi::OsString, fs, path::PathBuf};
    use uuid::Uuid;

    fn parse(args: &[&str]) -> Result<AppLaunch, String> {
        AppLaunch::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn capture_fixture_accepts_an_existing_isolated_data_dir() {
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
        assert!(!snapshot.seats.is_empty());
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
