use std::{
    fs, io,
    os::windows::{
        ffi::OsStrExt as _,
        fs::{FileTypeExt as _, MetadataExt as _},
    },
    path::Path,
};

use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{
            FOF_ALLOWUNDO, FOF_NOERRORUI, FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE,
            FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, OAIF_EXEC, OPENASINFO,
            SHCreateItemFromParsingName, SHOpenWithDialog,
        },
    },
    core::PCWSTR,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, MoveFileExW};

use super::item_name;
use crate::transcript::links;

pub(super) fn stage_duplicate(path: &Path, copy: &Path) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("No parent folder"))?;
    let staging = tempfile::Builder::new()
        .prefix(".hull-copy-")
        .tempdir_in(directory)?;
    let staged = staging.path().join("item");
    copy_item(path, &staged)?;

    let from = wide(&staged);
    let to = wide(copy);
    // No replacement flag: a file or folder created at the destination wins.
    // SAFETY: both paths are NUL-terminated and live until MoveFileExW returns.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn copy_item(source: &Path, target: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    let kind = metadata.file_type();
    if kind.is_symlink_dir() {
        return std::os::windows::fs::symlink_dir(fs::read_link(source)?, target);
    }
    if kind.is_symlink_file() {
        return std::os::windows::fs::symlink_file(fs::read_link(source)?, target);
    }
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(
            "This Windows reparse point can’t be copied",
        ));
    }
    if kind.is_file() {
        return fs::copy(source, target).map(|_| ());
    }
    fs::create_dir(target)?;
    for child in fs::read_dir(source)? {
        let child = child?;
        copy_item(&child.path(), &target.join(child.file_name()))?;
    }
    Ok(())
}

pub(super) fn trash(path: &Path) -> Result<Option<String>, String> {
    let display = item_name(path);
    let path = path.to_owned();
    let canceled = shell_call(move || {
        let path = wide(dunce::simplified(&path));
        // SAFETY: the thread is in an STA, and the absolute path stays live during the call.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            operation.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_WANTNUKEWARNING
                    | FOFX_EARLYFAILURE
                    | FOF_NOERRORUI,
            )?;
            operation.DeleteItem(&item, None)?;
            operation.PerformOperations()?;
            operation
                .GetAnyOperationsAborted()
                .map(|value| value.as_bool())
        }
    })
    .map_err(|error| format!("Couldn’t move {display} to the Recycle Bin: {error}"))?;
    Ok((!canceled).then(|| format!("Moved {display} to the Recycle Bin")))
}

pub(super) fn open_with(path: &Path, owner: usize) -> Result<Option<String>, String> {
    let path = links::safe_external_file(path)
        .ok_or_else(|| format!("Couldn’t open {}", item_name(path)))?;
    let display = item_name(&path);
    shell_call(move || {
        let file = wide(dunce::simplified(&path));
        let chooser = OPENASINFO {
            pcszFile: PCWSTR(file.as_ptr()),
            pcszClass: PCWSTR::null(),
            oaifInFlags: OAIF_EXEC,
        };
        // SAFETY: the file buffer and OPENASINFO outlive the synchronous Shell call.
        match unsafe { SHOpenWithDialog(Some(HWND(owner as *mut _)), &chooser) } {
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
            result => result,
        }
    })
    .map_err(|error| format!("Couldn’t open {display} with another app: {error}"))?;
    Ok(None)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn shell_call<T: Send + 'static>(
    action: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
) -> Result<T, String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: balances successful initialization on this same dedicated thread.
            unsafe { CoUninitialize() };
        }
    }

    std::thread::Builder::new()
        .name("hull-explorer".to_owned())
        .spawn(move || {
            // SAFETY: this dedicated thread has never initialized COM.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
            let _apartment = Apartment;
            action()
        })
        .map_err(|error| error.to_string())?
        .join()
        .map_err(|_| "Explorer worker stopped unexpectedly".to_owned())?
        .map_err(|error| error.to_string())
}
