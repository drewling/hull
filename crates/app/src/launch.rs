use std::{
    env,
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone)]
pub struct AppLaunch {
    pub data_dir: Option<PathBuf>,
    #[cfg(windows)]
    pub install_managed: bool,
    pub shell_path: Option<PathBuf>,
    pub inherited_shell_environment: Vec<(OsString, OsString)>,
}

impl AppLaunch {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut data_dir = None;
        #[cfg(windows)]
        let mut install_managed = false;

        while let Some(argument) = args.next() {
            let argument = argument
                .into_string()
                .map_err(|_| "Command-line options must be valid UTF-8".to_owned())?;
            match argument.as_str() {
                #[cfg(windows)]
                "--install-managed" => {
                    if install_managed {
                        return Err("--install-managed may be specified only once".to_owned());
                    }
                    install_managed = true;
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

        if let Some(data_dir) = &data_dir {
            validate_scratch_dir(data_dir)?;
        }
        Ok(Self {
            data_dir,
            #[cfg(windows)]
            install_managed,
            shell_path: None,
            inherited_shell_environment: Vec::new(),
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
        #[cfg(windows)]
        return Err("--data-dir must not overlap Hull's normal data directory".to_owned());
        #[cfg(not(windows))]
        return Err("--data-dir must not overlap Application Support/Hull".to_owned());
    }
    Ok(())
}

pub(crate) fn owner_data_dir() -> Result<PathBuf, String> {
    hull_cli::default_data_dir().map_err(|_| {
        if cfg!(windows) {
            "Hull data directory is unavailable".to_owned()
        } else {
            "Home directory is unavailable".to_owned()
        }
    })
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        // The existing ancestors have been resolved by the filesystem. The Hull directory
        // name may still be part of a nonexistent suffix and can differ in ASCII case.
        let left = PathBuf::from(left.as_os_str().to_ascii_lowercase());
        let right = PathBuf::from(right.as_os_str().to_ascii_lowercase());
        left.starts_with(&right) || right.starts_with(&left)
    }
    #[cfg(not(windows))]
    {
        left.starts_with(right) || right.starts_with(left)
    }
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
    if cfg!(windows) {
        "Usage: hull-app [--data-dir PATH] [--install-managed]"
    } else {
        "Usage: hull [--data-dir PATH]"
    }
}

#[cfg(test)]
mod tests {
    use super::{AppLaunch, owner_data_dir};
    use std::ffi::OsString;

    fn parse(args: &[&str]) -> Result<AppLaunch, String> {
        AppLaunch::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn data_dir_inside_owner_data_directory_is_refused() {
        let owner_data = owner_data_dir().unwrap();
        let child = owner_data.join("capture");
        assert!(parse(&["--data-dir", child.to_str().expect("UTF-8 owner path"),]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn data_dir_inside_a_case_variant_of_the_owner_directory_is_refused() {
        let child = owner_data_dir()
            .unwrap()
            .with_file_name("hUlL")
            .join("capture");
        assert!(parse(&["--data-dir", child.to_str().expect("UTF-8 owner path"),]).is_err());
    }
}
