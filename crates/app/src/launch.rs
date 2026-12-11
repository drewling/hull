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
    #[cfg(windows)]
    pub quick_entry: Option<hull_cli::QuickEntryRequest>,
    #[cfg(windows)]
    pub sendto_action: Option<SendToAction>,
    pub shell_path: Option<PathBuf>,
    pub inherited_shell_environment: Vec<(OsString, OsString)>,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub enum SendToAction {
    Register,
    Unregister,
}

impl AppLaunch {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut data_dir = None;
        #[cfg(windows)]
        let mut install_managed = false;
        #[cfg(windows)]
        let mut quick_entry = None::<hull_cli::QuickEntryRequest>;
        #[cfg(windows)]
        let mut quick_entry_text = None::<String>;
        #[cfg(windows)]
        let mut source_app = None::<String>;
        #[cfg(windows)]
        let mut sendto_action = None;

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
                #[cfg(windows)]
                "--quick-entry" => {
                    if quick_entry.is_some() {
                        return Err("--quick-entry may be specified only once".to_owned());
                    }
                    quick_entry = Some(hull_cli::QuickEntryRequest::default());
                }
                #[cfg(windows)]
                "--register-sendto" => {
                    if sendto_action.replace(SendToAction::Register).is_some() {
                        return Err("only one Send to action may be specified".to_owned());
                    }
                }
                #[cfg(windows)]
                "--unregister-sendto" => {
                    if sendto_action.replace(SendToAction::Unregister).is_some() {
                        return Err("only one Send to action may be specified".to_owned());
                    }
                }
                #[cfg(windows)]
                "--text" => {
                    if quick_entry_text.is_some() {
                        return Err("--text may be specified only once".to_owned());
                    }
                    quick_entry_text = Some(next_value(&mut args, "--text")?);
                }
                #[cfg(windows)]
                "--source-app" => {
                    if source_app.is_some() {
                        return Err("--source-app may be specified only once".to_owned());
                    }
                    source_app = Some(next_value(&mut args, "--source-app")?);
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
                #[cfg(windows)]
                value if !value.starts_with('-') && quick_entry.is_some() => {
                    quick_entry
                        .as_mut()
                        .expect("checked above")
                        .paths
                        .push(PathBuf::from(value));
                }
                _ => return Err(format!("unknown argument: {argument}\n{}", usage())),
            }
        }

        if let Some(data_dir) = &data_dir {
            validate_scratch_dir(data_dir)?;
        }
        #[cfg(windows)]
        {
            if install_managed && quick_entry.is_some() {
                return Err("--install-managed and --quick-entry cannot be combined".to_owned());
            }
            if sendto_action.is_some() && (install_managed || quick_entry.is_some()) {
                return Err("Send to registration must run on its own".to_owned());
            }
            if (quick_entry_text.is_some() || source_app.is_some()) && quick_entry.is_none() {
                return Err("--text and --source-app require --quick-entry".to_owned());
            }
            if let Some(request) = &mut quick_entry {
                request.text = quick_entry_text;
                request.source_app = source_app;
            }
        }
        Ok(Self {
            data_dir,
            #[cfg(windows)]
            install_managed,
            #[cfg(windows)]
            quick_entry,
            #[cfg(windows)]
            sendto_action,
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
        "Usage: hull-app [--data-dir PATH] [--install-managed | --register-sendto | --unregister-sendto | --quick-entry [--text TEXT] [--source-app APP] [FILE...]]"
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

    #[cfg(windows)]
    #[test]
    fn quick_entry_accepts_selection_and_files_without_sending_them() {
        let launch = parse(&[
            "--quick-entry",
            "--source-app",
            "Mail",
            "--text",
            "Invoice 0423 is overdue",
            "C:\\Temp\\invoice.pdf",
        ])
        .unwrap();
        let request = launch.quick_entry.unwrap();
        assert_eq!(request.source_app.as_deref(), Some("Mail"));
        assert_eq!(request.text.as_deref(), Some("Invoice 0423 is overdue"));
        assert_eq!(
            request.paths,
            [std::path::PathBuf::from("C:\\Temp\\invoice.pdf")]
        );
        assert!(parse(&["--text", "selection"]).is_err());
        assert!(parse(&["--install-managed", "--quick-entry"]).is_err());
        assert!(parse(&["--register-sendto", "--quick-entry"]).is_err());
    }
}
