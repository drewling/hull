use std::{
    os::windows::ffi::OsStrExt as _,
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
};

use windows::{
    Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW},
    core::{PCWSTR, PWSTR, w},
};
use windows_sys::Win32::Storage::FileSystem::GetBinaryTypeW;

pub(super) fn has_native_prefix(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(_)))
}

pub(super) fn is_shell_path(path: &Path) -> bool {
    let mut parts = path.components();
    let valid_prefix = match parts.next() {
        Some(Component::Prefix(prefix)) => matches!(
            prefix.kind(),
            Prefix::Disk(_)
                | Prefix::UNC(_, _)
                | Prefix::VerbatimDisk(_)
                | Prefix::VerbatimUNC(_, _)
        ),
        _ => false,
    };
    valid_prefix
        && path.has_root()
        && parts.all(|component| match component {
            Component::Normal(name) => name.to_str().is_some_and(|name| {
                // A colon inside a component selects an alternate data stream.
                !name.contains(':') && !name.ends_with(['.', ' '])
            }),
            _ => true,
        })
}

/// Do not even stat a network target unless the user is already working in that folder.
pub(super) fn allowed_destination(path: &Path, base: Option<&Path>) -> bool {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => {
                is_shell_path(path)
                    && base.is_some_and(|base| {
                        path.strip_prefix(base).is_ok_and(|rest| {
                            rest.components().all(|part| {
                                matches!(part, Component::Normal(_) | Component::CurDir)
                            })
                        })
                    })
            }
            _ => is_shell_path(path),
        },
        _ => true,
    }
}

pub(super) fn executable(path: &Path) -> bool {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut binary_type = 0;
    // SAFETY: the path buffer is NUL-terminated and binary_type is writable.
    unsafe { GetBinaryTypeW(wide.as_ptr(), &mut binary_type) != 0 }
}

pub(super) fn executable_extension(extension: &str) -> bool {
    matches!(
        extension,
        "application"
            | "appinstaller"
            | "pyw"
            | "appref-ms"
            | "appx"
            | "appxbundle"
            | "chm"
            | "cmd"
            | "com"
            | "cpl"
            | "dll"
            | "diagcab"
            | "gadget"
            | "hta"
            | "inf"
            | "ins"
            | "isp"
            | "jse"
            | "lnk"
            | "msc"
            | "msi"
            | "msix"
            | "msixbundle"
            | "msp"
            | "mst"
            | "ocx"
            | "pif"
            | "ps1"
            | "ps1xml"
            | "ps2"
            | "psc1"
            | "psd1"
            | "psm1"
            | "reg"
            | "scf"
            | "scr"
            | "sct"
            | "settingcontent-ms"
            | "shb"
            | "shs"
            | "url"
            | "vb"
            | "vbe"
            | "vbs"
            | "website"
            | "ws"
            | "wsc"
            | "wsf"
            | "wsh"
            | "library-ms"
            | "search-ms"
            | "theme"
            | "themepack"
    )
}

pub(super) fn open_html(path: &Path, fragment: Option<&str>) -> Option<()> {
    let mut url = url::Url::from_file_path(super::safe_external_file(path)?).ok()?;
    url.set_fragment(fragment);
    // Launch the HTTPS handler with a file URL so the HTML association cannot override
    // the browser or cause the shell to discard a fragment.
    let browser = default_browser()?;
    Command::new(browser).arg(url.as_str()).spawn().ok()?;
    Some(())
}

fn default_browser() -> Option<PathBuf> {
    let mut length = 0;
    // SAFETY: a null output pointer queries only the required UTF-16 character count.
    unsafe {
        let _ = AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            w!("https"),
            PCWSTR::null(),
            None,
            &mut length,
        );
    }
    if length == 0 || length > 32_768 {
        return None;
    }
    let mut path = vec![0_u16; length as usize];
    // SAFETY: path holds the number of writable characters supplied to the function.
    unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            w!("https"),
            PCWSTR::null(),
            Some(PWSTR(path.as_mut_ptr())),
            &mut length,
        )
        .ok()
        .ok()?;
    }
    let browser = PathBuf::from(
        String::from_utf16(path.get(..path.iter().position(|unit| *unit == 0)?)?).ok()?,
    );
    browser.is_absolute().then_some(browser)
}
