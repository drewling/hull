use std::{ffi::OsString, path::PathBuf};

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod desktop;

const USAGE: &str = "Hull Desktop Preview (native Windows x64 only)\nUsage: hull-desktop-preview --scratch-profile <absolute hull-desktop-preview-NAME directory>\nThe directory identifies the smoke run only; this preview reads and writes no profile files.\nProjects, providers, permissions, tools and process execution are unavailable.";

#[derive(Debug, PartialEq)]
enum Launch {
    Help,
    Preview(PathBuf),
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Launch, &'static str> {
    let mut args = args.into_iter();
    let first = args.next().ok_or(USAGE)?;
    if first == "--help" && args.next().is_none() {
        return Ok(Launch::Help);
    }
    if first != "--scratch-profile" {
        return Err(USAGE);
    }
    let profile = PathBuf::from(args.next().ok_or(USAGE)?);
    let valid_name = profile
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with("hull-desktop-preview-")
                && name.len() > "hull-desktop-preview-".len()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        });
    if args.next().is_some() || !profile.is_absolute() || !valid_name {
        return Err(USAGE);
    }
    Ok(Launch::Preview(profile))
}

fn main() {
    let launch = match parse(std::env::args_os().skip(1)) {
        Ok(launch) => launch,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    match launch {
        Launch::Help => println!("{USAGE}"),
        Launch::Preview(profile) => {
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            desktop::run(profile);
            #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
            {
                let _ = profile;
                eprintln!("Hull Desktop Preview requires native Windows x64.");
                std::process::exit(2);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_operations_never_select_a_preview_or_open_a_path() {
        for option in ["--project", "--data-dir", "--provider", "--tool", "--permissions", "--run"] {
            assert!(parse([OsString::from(option), OsString::from("synthetic")]).is_err());
        }
        assert!(parse(Vec::<OsString>::new()).is_err());
        assert!(parse(["--scratch-profile".into(), "relative".into()]).is_err());
        let profile = std::env::temp_dir().join("hull-desktop-preview-synthetic");
        assert_eq!(
            parse(["--scratch-profile".into(), profile.clone().into_os_string()]),
            Ok(Launch::Preview(profile.clone()))
        );
        assert!(parse([
            "--scratch-profile".into(),
            profile.into_os_string(),
            "--project".into(),
            "synthetic".into(),
        ]).is_err());
    }
}
