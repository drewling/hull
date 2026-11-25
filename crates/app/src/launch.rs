#[cfg(test)]
use crate::view_model::SeatRoster;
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
    #[cfg(test)]
    pub fixture: Option<SeatRoster>,
}

impl AppLaunch {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut data_dir = None;

        while let Some(argument) = args.next() {
            let argument = argument
                .into_string()
                .map_err(|_| "Command-line options must be valid UTF-8".to_owned())?;
            match argument.as_str() {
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

        if let Some(data_dir) = &data_dir {
            validate_scratch_dir(data_dir)?;
        }
        Ok(Self {
            data_dir,
            shell_path: None,
            inherited_shell_environment: Vec::new(),
            #[cfg(test)]
            fixture: None,
        })
    }
}

fn next_value(args: &mut impl Iterator<Item = OsString>, option: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{option} requires a value"))?
        .into_string()
        .map_err(|_| format!("{option} value must be valid UTF-8"))
}

fn validate_scratch_dir(path: &Path) -> Result<(), String> {
    let resolved = resolve_path(path)?;
    let owner_data = resolve_path(&owner_data_dir()?)?;
    if paths_overlap(&resolved, &owner_data) {
        return Err("--data-dir must not overlap Application Support/Hull".to_owned());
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
    "Usage: hull [--data-dir PATH]"
}

#[cfg(test)]
mod tests {
    use super::AppLaunch;
    use std::{ffi::OsString, path::PathBuf};

    fn parse(args: &[&str]) -> Result<AppLaunch, String> {
        AppLaunch::parse(args.iter().map(OsString::from))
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
        assert!(parse(&["--data-dir", child.to_str().expect("UTF-8 owner path"),]).is_err());
    }
}
