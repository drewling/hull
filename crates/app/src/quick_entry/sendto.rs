//! Per-user Explorer Send to shortcut for the Quick Entry launcher.

use std::{
    ffi::{OsStr, OsString},
    fs,
    os::windows::ffi::{OsStrExt as _, OsStringExt as _},
    path::{Path, PathBuf},
    thread,
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_SendTo, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
        },
    },
    core::{Interface as _, PCWSTR},
};

const LINK_NAME: &str = "Send to Hull.lnk";

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this runs on the same thread that successfully initialized COM.
        unsafe { CoUninitialize() };
    }
}

fn in_apartment<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    thread::spawn(move || {
        // SAFETY: this dedicated thread has not initialized COM yet.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|error| format!("initialize Shell COM: {error}"))?;
        let _apartment = Apartment;
        operation()
    })
    .join()
    .map_err(|_| "Explorer shortcut worker stopped unexpectedly".to_owned())?
}

fn sendto_folder() -> Result<PathBuf, String> {
    // SAFETY: COM is initialized on this thread; the returned allocation is freed below.
    let pointer = unsafe { SHGetKnownFolderPath(&FOLDERID_SendTo, KF_FLAG_DEFAULT, None) }
        .map_err(|error| format!("find Explorer Send to folder: {error}"))?;
    // SAFETY: SHGetKnownFolderPath returned a NUL-terminated UTF-16 allocation.
    let path = unsafe {
        let mut length = 0;
        while *pointer.0.add(length) != 0 {
            length += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(
            pointer.0, length,
        )));
        CoTaskMemFree(Some(pointer.0.cast()));
        path
    };
    Ok(path)
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn quote_windows_argument(value: &OsStr) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for character in value.to_string_lossy().chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

fn arguments(data_dir: Option<&Path>) -> String {
    data_dir.map_or_else(
        || "--quick-entry".to_owned(),
        |path| {
            format!(
                "--data-dir {} --quick-entry",
                quote_windows_argument(path.as_os_str())
            )
        },
    )
}

fn shell_link() -> Result<IShellLinkW, String> {
    // SAFETY: COM is initialized and ShellLink is an in-process Shell COM class.
    unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|error| format!("create Explorer shortcut: {error}"))
}

fn link_matches(path: &Path, executable: &Path, expected_arguments: &str) -> Result<bool, String> {
    let link = shell_link()?;
    let persist: IPersistFile = link
        .cast()
        .map_err(|error| format!("inspect Explorer shortcut: {error}"))?;
    // SAFETY: the UTF-16 path and both output buffers remain alive for the call.
    unsafe { persist.Load(PCWSTR(wide(path.as_os_str()).as_ptr()), STGM_READ) }
        .map_err(|error| format!("read Explorer shortcut: {error}"))?;
    let mut target = [0_u16; 32768];
    let mut args = [0_u16; 4096];
    // SAFETY: the Shell writes at most the lengths of the supplied output buffers.
    unsafe {
        link.GetPath(&mut target, std::ptr::null_mut(), 0)
            .map_err(|error| format!("read Explorer shortcut target: {error}"))?;
        link.GetArguments(&mut args)
            .map_err(|error| format!("read Explorer shortcut arguments: {error}"))?;
    }
    let target = PathBuf::from(OsString::from_wide(
        &target[..target
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(target.len())],
    ));
    let args = String::from_utf16_lossy(
        &args[..args
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(args.len())],
    );
    let same_target = match (fs::canonicalize(target), fs::canonicalize(executable)) {
        (Ok(target), Ok(executable)) => target == executable,
        _ => false,
    };
    Ok(same_target && args == expected_arguments)
}

fn create_link(path: &Path, executable: &Path, args: &str) -> Result<(), String> {
    let link = shell_link()?;
    let target = wide(executable.as_os_str());
    let arguments = wide(OsStr::new(args));
    let description = wide(OsStr::new("Send selected files to Hull Quick Entry"));
    // SAFETY: the UTF-16 buffers remain alive during each Shell COM call.
    unsafe {
        link.SetPath(PCWSTR(target.as_ptr()))
            .map_err(|error| format!("set Explorer shortcut target: {error}"))?;
        link.SetArguments(PCWSTR(arguments.as_ptr()))
            .map_err(|error| format!("set Explorer shortcut arguments: {error}"))?;
        link.SetDescription(PCWSTR(description.as_ptr()))
            .map_err(|error| format!("describe Explorer shortcut: {error}"))?;
    }
    let persist: IPersistFile = link
        .cast()
        .map_err(|error| format!("save Explorer shortcut: {error}"))?;
    // SAFETY: the UTF-16 path remains alive until IPersistFile::Save returns.
    unsafe { persist.Save(PCWSTR(wide(path.as_os_str()).as_ptr()), true) }
        .map_err(|error| format!("write Explorer shortcut: {error}"))
}

fn register_in(folder: &Path, executable: &Path, data_dir: Option<&Path>) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|error| format!("open Explorer Send to folder: {error}"))?;
    let path = folder.join(LINK_NAME);
    let args = arguments(data_dir);
    if path.exists() {
        return if link_matches(&path, executable, &args)? {
            Ok(())
        } else {
            Err("a different Send to Hull shortcut already exists".to_owned())
        };
    }
    let temporary = folder.join(format!(".Send to Hull-{}.lnk", uuid::Uuid::new_v4()));
    let result = create_link(&temporary, executable, &args).and_then(|()| {
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let source = wide(temporary.as_os_str());
        let target = wide(path.as_os_str());
        // No replacement flag, so a shortcut created concurrently stays intact.
        // SAFETY: both pointers are NUL-terminated buffers that live through the call.
        if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } != 0 {
            Ok(())
        } else {
            let error = std::io::Error::last_os_error();
            Err(format!("install Explorer shortcut: {error}"))
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Registers the current installation under Explorer's per-user Send to menu.
pub fn register(executable: &Path, data_dir: Option<&Path>) -> Result<(), String> {
    let executable = executable.to_owned();
    let data_dir = absolute_profile(data_dir)?;
    in_apartment(move || register_in(&sendto_folder()?, &executable, data_dir.as_deref()))
}

fn absolute_profile(data_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    data_dir
        .map(|path| {
            fs::canonicalize(path).or_else(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    std::path::absolute(path)
                } else {
                    Err(error)
                }
            })
        })
        .transpose()
        .map_err(|error| format!("resolve Explorer shortcut profile: {error}"))
}

/// Removes only the shortcut that targets this executable and data profile.
pub fn unregister(executable: &Path, data_dir: Option<&Path>) -> Result<(), String> {
    let executable = executable.to_owned();
    let data_dir = absolute_profile(data_dir)?;
    in_apartment(move || {
        let path = sendto_folder()?.join(LINK_NAME);
        if !path.exists() {
            return Ok(());
        }
        if !link_matches(&path, &executable, &arguments(data_dir.as_deref()))? {
            return Err("the Send to Hull shortcut belongs to another installation".to_owned());
        }
        fs::remove_file(path).map_err(|error| format!("remove Explorer shortcut: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_preserves_target_and_profile_and_refuses_replacement() {
        let folder = tempfile::tempdir().unwrap();
        let executable = std::env::current_exe().unwrap();
        let profile = folder.path().join("profile with spaces");
        in_apartment({
            let executable = executable.clone();
            let folder = folder.path().to_owned();
            let profile = profile.clone();
            move || {
                register_in(&folder, &executable, Some(&profile))?;
                register_in(&folder, &executable, Some(&profile))?;
                let link = folder.join(LINK_NAME);
                assert!(link_matches(
                    &link,
                    &executable,
                    &arguments(Some(&profile))
                )?);
                assert!(register_in(&folder, &executable, None).is_err());
                Ok(())
            }
        })
        .unwrap();
    }

    #[test]
    fn relative_profile_is_resolved_before_shortcut_creation() {
        let profile = absolute_profile(Some(Path::new("relative profile")))
            .unwrap()
            .unwrap();
        assert!(profile.is_absolute());
        assert!(profile.ends_with("relative profile"));
    }
}
