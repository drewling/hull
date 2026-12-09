//! Anchored, project-relative targets for Windows multi-file patches.
use super::{
    BoundProjectRoot, WindowsClaimIdentity, create, file_identity, open_parent, open_plain_file,
};
use cap_std::fs::Dir;
use hull_core::{ContentHash, ProjectRelativePath};
use hull_store::ProjectFileWriteError;
use std::{
    fs::File,
    io::{self, Read as _},
    mem::size_of,
    os::windows::io::AsRawHandle as _,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED},
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::{
        FILE_CASE_SENSITIVE_INFO, FileCaseSensitiveInfo, GetFileInformationByHandleEx,
    },
};

pub(crate) struct PatchEntry {
    // Retaining every directory handle prevents a sibling or ancestor move between
    // validation and installation. All file opens are relative to the pinned parent.
    ancestors: Vec<Dir>,
    leaf: String,
    parent_id: (u64, [u8; 16]),
    case_sensitive: bool,
    identity: Option<WindowsClaimIdentity>,
}

impl PatchEntry {
    pub(crate) fn read(
        root: &BoundProjectRoot,
        path: &ProjectRelativePath,
    ) -> io::Result<(Self, Option<Vec<u8>>)> {
        let (ancestors, leaf) = open_parent(root.verified_ancestors()?, path, false)?;
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        let parent_file = parent.try_clone()?.into_std_file();
        let parent_id = file_identity(&parent_file)?;
        let (identity, bytes) = match open_plain_file(parent, leaf) {
            Ok(mut file) => {
                let identity = WindowsClaimIdentity::for_existing_entry(&parent_file, &file)?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                (Some(identity), Some(bytes))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, None),
            Err(error) => return Err(error),
        };
        let case_sensitive = identity.is_none() && directory_case_sensitive(&parent_file)?;
        Ok((
            Self {
                ancestors,
                leaf: leaf.into(),
                parent_id,
                case_sensitive,
                identity,
            },
            bytes,
        ))
    }

    pub(crate) fn identity(&self) -> Option<&WindowsClaimIdentity> {
        self.identity.as_ref()
    }

    pub(crate) fn overlaps(&self, other: &Self) -> io::Result<bool> {
        if let (Some(first), Some(second)) = (self.identity(), other.identity()) {
            return Ok(first == second);
        }
        if self.parent_id != other.parent_id {
            return Ok(false);
        }
        let name = self
            .identity()
            .map_or(self.leaf.as_str(), |entry| &entry.canonical_leaf);
        let other_name = other
            .identity()
            .map_or(other.leaf.as_str(), |entry| &entry.canonical_leaf);
        if self.case_sensitive || other.case_sensitive {
            return Ok(name == other_name);
        }
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let other_name: Vec<u16> = other_name.encode_utf16().chain([0]).collect();
        // SAFETY: both names are NUL-terminated UTF-16 buffers and no input contains NUL.
        let result = unsafe { CompareStringOrdinal(name.as_ptr(), -1, other_name.as_ptr(), -1, 1) };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(result == CSTR_EQUAL)
    }

    pub(crate) fn install(
        &self,
        before: Option<&ContentHash>,
        after: Option<File>,
    ) -> Result<Option<ContentHash>, ProjectFileWriteError> {
        use ProjectFileWriteError::{Conflict, InvalidPath, Io};
        let parent = self.ancestors.last().ok_or(InvalidPath)?;
        let result = match (self.identity(), before, after) {
            (None, None, Some(mut content)) => {
                create::create_file_from_reader(parent, &self.leaf, &mut content).map(Some)
            }
            (Some(identity), Some(expected), Some(mut content)) => {
                let parent_file = parent.try_clone().map_err(|_| Io)?.into_std_file();
                match create::replace_file_from_reader(
                    &parent_file,
                    &identity.canonical_leaf,
                    expected,
                    &mut content,
                ) {
                    Ok(None) => return Err(Conflict),
                    result => result,
                }
            }
            (Some(identity), Some(expected), None) => {
                match create::delete_expected(parent, identity, expected) {
                    Ok(true) => Ok(None),
                    Ok(false) => return Err(Conflict),
                    Err(error) => Err(error),
                }
            }
            _ => return Err(InvalidPath),
        };
        result.map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound => Conflict,
            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => InvalidPath,
            _ => Io,
        })
    }
}

fn directory_case_sensitive(parent: &File) -> io::Result<bool> {
    let mut info = FILE_CASE_SENSITIVE_INFO { Flags: 0 };
    // SAFETY: the parent handle and writable output buffer outlive the call.
    let status = unsafe {
        GetFileInformationByHandleEx(
            parent.as_raw_handle(),
            FileCaseSensitiveInfo,
            (&mut info as *mut FILE_CASE_SENSITIVE_INFO).cast(),
            size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    };
    if status != 0 {
        return Ok(info.Flags & 1 != 0);
    }
    let error = io::Error::last_os_error();
    match error
        .raw_os_error()
        .and_then(|code| u32::try_from(code).ok())
    {
        Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED) => Ok(false),
        _ => Err(error),
    }
}
