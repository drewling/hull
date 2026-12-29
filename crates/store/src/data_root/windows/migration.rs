//! Explicit, offline ACL repair for profiles created by older Windows previews.

use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    os::windows::io::AsRawHandle,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::GENERIC_EXECUTE,
    Security::Authorization::SetSecurityInfo,
    Security::PROTECTED_DACL_SECURITY_INFORMATION,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FILE_READ_DATA, FILE_STREAM_INFO, FileIdInfo,
        FileStreamInfo, GetFileInformationByHandle, WRITE_DAC,
    },
};

/// Outcome of an explicit offline migration. A missing backup means it was already private.
pub struct ProfileAclMigration {
    pub backup: Option<PathBuf>,
    pub entries: usize,
}

struct Entry {
    relative: PathBuf,
    file: File,
    directory: bool,
    identity: (u64, [u8; 16]),
    bytes: u64,
}

/// Repairs only an existing profile, after a private and content-verified backup is complete.
pub fn migrate_legacy_profile_acl(
    profile: &Path,
    backup_base: &Path,
) -> io::Result<ProfileAclMigration> {
    let profile = std::path::absolute(profile)?;
    let metadata = fs::symlink_metadata(&profile)?;
    if !metadata.is_dir() {
        return Err(invalid_data("profile must be an existing directory"));
    }
    let guard = prepare_data_root(&profile).map_err(|error| context(error, "pin profile"))?;
    let profile = profile.canonicalize()?;
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let managed = resolve_existing_prefix(&PathBuf::from(local).join("Hull Desktop"))?;
        if path_contains(&managed, &profile) {
            return Err(invalid_data("profile lies under the managed installation"));
        }
    }
    let backup_candidate = std::path::absolute(backup_base)?;
    let backup_resolved = resolve_existing_prefix(&backup_candidate)?;
    if backup_candidate
        .components()
        .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
        || path_contains(&profile, &backup_resolved)
        || path_contains(&backup_resolved, &profile)
    {
        return Err(invalid_data(
            "profile and backup directory overlap or use relative components",
        ));
    }
    let sid = current_user_sid()?;
    let backup_parent = backup_candidate
        .parent()
        .ok_or_else(|| invalid_data("backup directory has no parent"))?;
    if !fs::symlink_metadata(backup_parent)?.is_dir() {
        return Err(invalid_data("backup parent must already be a directory"));
    }
    let backup_parent_guard = prepare_data_root(backup_parent)?;
    verify_backup_parent(&backup_parent_guard.directory, &sid)?;
    let backup_guard =
        prepare_data_root(&backup_candidate).map_err(|error| context(error, "pin backup base"))?;
    backup_guard.verify_private_tree()?;
    let backup_base = backup_candidate.canonicalize()?;
    if path_contains(&profile, &backup_base) || path_contains(&backup_base, &profile) {
        return Err(invalid_data("profile and backup directory overlap"));
    }

    // The coordinator excludes normal Hull processes. Source handles below exclude other writes.
    let _coordinator = crate::persistence::update_recovery::UpdateStore::lock(&profile)
        .map_err(|error| context(error, "lock profile offline"))?;
    if guard.verify_private_tree().is_ok() {
        return Ok(ProfileAclMigration {
            backup: None,
            entries: 0,
        });
    }
    let leaf = profile
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid_data("profile has no valid directory name"))?;
    let parent = guard
        ._ancestor_handles
        .last()
        .ok_or_else(|| invalid_data("profile parent is not pinned"))?;
    let root = open_migration_entry(parent, leaf, true, false)?;
    verify_owner_and_type(&root, &sid, true)?;
    let mut entries = inventory(&root, &sid)?;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let name = format!("profile-acl-{unique}-{}", std::process::id());
    let backup_path = backup_base.join(&name);
    let backup_handle = create_private_staging_directory(&backup_guard.directory, &name)?;
    // The creation handle includes DELETE. Close it before reopening without delete sharing.
    drop(backup_handle);
    let snapshot =
        prepare_data_root(&backup_path).map_err(|error| context(error, "pin snapshot"))?;
    let backup = make_backup(&snapshot, &root, &entries, &sid).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "snapshot incomplete at {}: {error}; profile ACLs unchanged",
                backup_path.display()
            ),
        )
    })?;
    snapshot.verify_private_tree().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "snapshot incomplete at {}: {error}; profile ACLs unchanged",
                backup_path.display()
            ),
        )
    })?;
    verify_inventory_unchanged(&root, &entries, &sid)
        .map_err(|error| with_retained_backup(error, &backup_path))?;

    // Harden the root first so new children inherit only the owner ACE.
    set_private_dacl(&root, &sid, true)
        .map_err(|error| with_retained_backup(error, &backup_path))?;
    for entry in &mut entries {
        verify_owner_and_type(&entry.file, &sid, entry.directory)
            .map_err(|error| with_retained_backup(error, &backup_path))?;
        set_private_dacl(&entry.file, &sid, entry.directory)
            .map_err(|error| with_retained_backup(error, &backup_path))?;
    }
    guard
        .verify_private_tree()
        .map_err(|error| with_retained_backup(error, &backup_path))?;
    verify_inventory_unchanged(&root, &entries, &sid)
        .map_err(|error| with_retained_backup(error, &backup_path))?;
    drop(entries);
    drop(root);
    Ok(ProfileAclMigration {
        backup: Some(backup_path),
        entries: backup,
    })
}

fn with_retained_backup(error: io::Error, path: &Path) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("{error}; verified backup retained at {}", path.display()),
    )
}

fn path_contains(parent: &Path, child: &Path) -> bool {
    let parent = PathBuf::from(parent.as_os_str().to_ascii_lowercase());
    let child = PathBuf::from(child.as_os_str().to_ascii_lowercase());
    child.starts_with(parent)
}

fn resolve_existing_prefix(path: &Path) -> io::Result<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        match fs::symlink_metadata(&existing) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(
                    existing
                        .file_name()
                        .ok_or_else(|| invalid_data("backup path has no existing ancestor"))?
                        .to_owned(),
                );
                if !existing.pop() {
                    return Err(invalid_data("backup path has no existing ancestor"));
                }
            }
            Err(error) => return Err(error),
        }
    }
    let mut resolved = existing.canonicalize()?;
    for name in missing.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

fn verify_backup_parent(parent: &File, sid: &str) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_EA;

    let user = sid_from_string(sid)?;
    let system = sid_from_string("S-1-5-18")?;
    let administrators = sid_from_string("S-1-5-32-544")?;
    let trusted = |candidate| {
        [user.0, system.0, administrators.0].iter().any(
            |expected| unsafe { windows_sys::Win32::Security::EqualSid(candidate, *expected) } != 0,
        )
    };
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            parent.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = LocalSecurityDescriptor(descriptor);
    if !trusted(owner) {
        return Err(invalid_data("backup parent has an untrusted owner"));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut actual_dacl = ptr::null_mut();
    if unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut actual_dacl, &mut defaulted)
    } == 0
        || present == 0
        || actual_dacl.is_null()
    {
        return Err(invalid_data("backup parent has no restrictive DACL"));
    }
    let read_only = FILE_LIST_DIRECTORY
        | FILE_READ_EA
        | FILE_TRAVERSE_ACCESS
        | FILE_READ_ATTRIBUTES_ACCESS
        | READ_CONTROL_ACCESS
        | SYNCHRONIZE_ACCESS
        | GENERIC_READ
        | GENERIC_EXECUTE;
    for index in 0..unsafe { (*actual_dacl).AceCount } {
        let mut ace_ptr = ptr::null_mut();
        if unsafe { GetAce(actual_dacl, u32::from(index), &mut ace_ptr) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
        if ace.Header.AceType == 1 {
            continue;
        }
        if ace.Header.AceType != 0 {
            return Err(invalid_data("backup parent has an unsupported access rule"));
        }
        let ace_sid = (&ace.SidStart as *const u32).cast_mut().cast();
        if !trusted(ace_sid) && ace.Mask & !read_only != 0 {
            return Err(invalid_data(
                "backup parent grants a non-owner write or delete right",
            ));
        }
    }
    Ok(())
}

fn inventory(root: &File, sid: &str) -> io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    let mut pending = vec![(root.try_clone()?, PathBuf::new())];
    while let Some((directory, relative)) = pending.pop() {
        let listing = Dir::from_std_file(directory.try_clone()?);
        for item in listing.entries()? {
            let item = item?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| invalid_data("profile entry name is not valid Unicode"))?;
            let child_relative = relative.join(&name);
            let is_directory = item.file_type()?.is_dir();
            let lock = child_relative == Path::new("hull.sqlite.lock");
            let child = open_migration_entry(&directory, &name, is_directory, lock)?;
            verify_owner_and_type(&child, sid, is_directory)?;
            if is_directory {
                pending.push((child.try_clone()?, child_relative.clone()));
            }
            let identity = file_identity(&child)?;
            let bytes = child.metadata()?.len();
            found.push(Entry {
                relative: child_relative,
                file: child,
                directory: is_directory,
                identity,
                bytes,
            });
        }
    }
    Ok(found)
}

fn file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut information = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileIdInfo,
            (&mut information as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((
        information.VolumeSerialNumber,
        information.FileId.Identifier,
    ))
}

fn verify_inventory_unchanged(root: &File, entries: &[Entry], sid: &str) -> io::Result<()> {
    let expected: HashMap<_, _> = entries
        .iter()
        .map(|entry| {
            (
                entry.relative.clone(),
                (entry.identity, entry.bytes, entry.directory),
            )
        })
        .collect();
    let mut found = 0;
    let mut pending = vec![(root.try_clone()?, PathBuf::new())];
    while let Some((directory, relative)) = pending.pop() {
        let listing = Dir::from_std_file(directory.try_clone()?);
        for item in listing.entries()? {
            let item = item?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| invalid_data("profile entry name is not valid Unicode"))?;
            let child_relative = relative.join(&name);
            let is_directory = item.file_type()?.is_dir();
            let Some(&(identity, bytes, expected_directory)) = expected.get(&child_relative) else {
                return Err(invalid_data("profile tree changed during snapshot"));
            };
            if is_directory != expected_directory {
                return Err(invalid_data("profile entry type changed during snapshot"));
            }
            let lock = child_relative == Path::new("hull.sqlite.lock");
            let child = open_migration_entry(&directory, &name, is_directory, lock)?;
            verify_owner_and_type(&child, sid, is_directory)?;
            if file_identity(&child)? != identity || child.metadata()?.len() != bytes {
                return Err(invalid_data("profile entry changed during snapshot"));
            }
            found += 1;
            if is_directory {
                pending.push((child, child_relative));
            }
        }
    }
    if found != entries.len() {
        return Err(invalid_data("profile tree changed during snapshot"));
    }
    Ok(())
}

fn open_migration_entry(
    parent: &File,
    name: &str,
    directory: bool,
    lock: bool,
) -> io::Result<File> {
    validate_leaf_name(name)?;
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    let length = u16::try_from(wide.len() * 2)
        .map_err(|_| invalid_data("profile entry name is too long"))?;
    let mut object_name = UnicodeString {
        length,
        maximum_length: length,
        buffer: wide.as_mut_ptr(),
    };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: parent.as_raw_handle().cast(),
        object_name: &mut object_name,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: ptr::null_mut(),
        security_quality_of_service: ptr::null_mut(),
    };
    let mut handle = ptr::null_mut();
    let mut status_block = IoStatusBlock {
        status: IoStatusValue { status: 0 },
        information: 0,
    };
    let access = READ_CONTROL_ACCESS
        | WRITE_DAC
        | FILE_READ_ATTRIBUTES_ACCESS
        | SYNCHRONIZE_ACCESS
        | if directory {
            FILE_LIST_DIRECTORY
        } else if lock {
            0
        } else {
            FILE_READ_DATA
        };
    let options = FILE_OPEN_REPARSE_POINT
        | FILE_SYNCHRONOUS_IO_NONALERT
        | if directory {
            FILE_DIRECTORY_FILE
        } else {
            FILE_NON_DIRECTORY_FILE
        };
    let share = FILE_SHARE_READ | if lock { FILE_SHARE_WRITE } else { 0 };
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status_block,
            ptr::null(),
            if directory {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                FILE_ATTRIBUTE_NORMAL
            },
            share,
            FILE_OPEN,
            options,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(ntstatus_error(status));
    }
    Ok(unsafe { File::from_raw_handle(handle.cast()) })
}

fn verify_owner_and_type(file: &File, sid: &str, directory: bool) -> io::Result<()> {
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
    {
        return Err(invalid_data(
            "profile contains a reparse point or changed entry type",
        ));
    }
    if !directory {
        let mut information = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut information) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if information.nNumberOfLinks != 1 {
            return Err(invalid_data("profile file has another hard link"));
        }
        // The backup copies the default data stream only. Refuse any extra stream.
        let mut stream_buffer = [0u64; 512];
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle().cast(),
                FileStreamInfo,
                stream_buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&stream_buffer) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let stream = unsafe { &*stream_buffer.as_ptr().cast::<FILE_STREAM_INFO>() };
        let units = usize::try_from(stream.StreamNameLength / 2)
            .map_err(|_| invalid_data("profile stream name is invalid"))?;
        if stream.NextEntryOffset != 0
            || stream.StreamNameLength % 2 != 0
            || units > (std::mem::size_of_val(&stream_buffer) - 24) / 2
        {
            return Err(invalid_data("profile file has an unexpected data stream"));
        }
        let name = unsafe { std::slice::from_raw_parts(stream.StreamName.as_ptr(), units) };
        if name != "::$DATA".encode_utf16().collect::<Vec<_>>() {
            return Err(invalid_data("profile file has an unexpected data stream"));
        }
    }
    let mut owner = ptr::null_mut();
    let mut security = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut security,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let security = LocalSecurityDescriptor(security);
    let expected = sid_from_string(sid)?;
    if unsafe { windows_sys::Win32::Security::EqualSid(owner, expected.0) } == 0 {
        return Err(invalid_data("profile entry has an unexpected owner"));
    }
    drop(security);
    Ok(())
}

fn make_backup(
    snapshot: &PinnedDataRoot,
    root: &File,
    entries: &[Entry],
    sid: &str,
) -> io::Result<usize> {
    let backup = Dir::from_std_file(snapshot.directory.try_clone()?);
    backup.create_dir("data")?;
    let data = backup.open_dir("data")?;
    let mut manifest = Vec::new();
    let mut count = 0;
    for entry in entries {
        if entry.relative == Path::new("hull.sqlite.lock") {
            continue;
        }
        verify_owner_and_type(&entry.file, sid, entry.directory)?;
        if entry.directory {
            data.create_dir_all(&entry.relative)?;
            manifest.push(serde_json::json!({"path": entry.relative.to_string_lossy().replace('\\', "/"), "directory": true}));
            continue;
        }
        if let Some(parent) = entry.relative.parent() {
            data.create_dir_all(parent)?;
        }
        let mut source = entry.file.try_clone()?;
        source.seek(SeekFrom::Start(0))?;
        let mut target = data.create(&entry.relative)?;
        let mut digest = Sha256::new();
        let mut bytes = 0u64;
        let mut buffer = [0u8; 65536];
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            target.write_all(&buffer[..read])?;
            bytes += read as u64;
        }
        target.sync_all()?;
        drop(target);
        let expected = digest.finalize();
        let mut copied = data.open(&entry.relative)?;
        let mut actual = Sha256::new();
        let mut copied_bytes = 0u64;
        loop {
            let read = copied.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            actual.update(&buffer[..read]);
            copied_bytes += read as u64;
        }
        if copied_bytes != bytes || actual.finalize().as_slice() != expected.as_slice() {
            return Err(invalid_data("snapshot file content did not match source"));
        }
        let hash = expected
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        manifest.push(serde_json::json!({"path": entry.relative.to_string_lossy().replace('\\', "/"), "bytes": bytes, "sha256": hash}));
        count += 1;
    }
    let mut file = backup.create("manifest.json")?;
    serde_json::to_writer_pretty(
        &mut file,
        &serde_json::json!({
            "format": 1,
            "profile_files": manifest,
            "omitted": ["hull.sqlite.lock"]
        }),
    )?;
    file.sync_all()?;
    verify_owner_and_type(root, sid, true)?;
    Ok(count)
}

fn set_private_dacl(file: &File, sid: &str, directory: bool) -> io::Result<()> {
    let descriptor = private_security_descriptor(sid, directory)?;
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl = ptr::null_mut();
    if unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted) }
        == 0
        || present == 0
        || dacl.is_null()
    {
        return Err(invalid_data("owner-only ACL descriptor is invalid"));
    }
    let status = unsafe {
        SetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            ptr::null(),
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    fn scratch_profile(scratch: &Path) -> (PathBuf, PathBuf) {
        let profile = scratch.join("legacy");
        let private_parent = scratch.join("private backup parent");
        prepare_data_root(&private_parent)
            .unwrap()
            .verify_private()
            .unwrap();
        let backups = private_parent.join("backups");
        fs::create_dir(&profile).unwrap();
        drop(crate::Store::open(profile.join("hull.sqlite")).unwrap());
        (profile, backups)
    }

    fn open_profile_entry(profile: &Path, name: &str, directory: bool) -> File {
        let guard = prepare_data_root(profile).unwrap();
        let root_name = profile.file_name().unwrap().to_str().unwrap();
        let parent = guard._ancestor_handles.last().unwrap();
        let root = open_migration_entry(parent, root_name, true, false).unwrap();
        if name.is_empty() {
            root
        } else {
            open_migration_entry(&root, name, directory, false).unwrap()
        }
    }

    fn make_shared(file: &File, directory: bool, other_rights: &str) {
        let sid = current_user_sid().unwrap();
        let flags = if directory { "OICI" } else { "" };
        let sddl = format!("D:P(A;{flags};FA;;;{sid})(A;{flags};{other_rights};;;WD)");
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut descriptor = ptr::null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            },
            0
        );
        let descriptor = LocalSecurityDescriptor(descriptor);
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = ptr::null_mut();
        assert_ne!(
            unsafe {
                GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted)
            },
            0
        );
        assert_ne!(present, 0);
        assert_eq!(
            unsafe {
                SetSecurityInfo(
                    file.as_raw_handle().cast(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    dacl,
                    ptr::null(),
                )
            },
            0
        );
    }

    #[test]
    fn legacy_profile_keeps_verified_backup_and_rerun_is_noop() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, backups) = scratch_profile(scratch.path());
        fs::create_dir(profile.join("nested")).unwrap();
        let database = fs::read(profile.join("hull.sqlite")).unwrap();
        fs::write(profile.join("nested").join("note.txt"), b"disposable note").unwrap();
        let first = migrate_legacy_profile_acl(&profile, &backups).unwrap();
        let backup = first.backup.unwrap();
        assert!(first.entries >= 2);
        assert_eq!(fs::read(backup.join("data/hull.sqlite")).unwrap(), database);
        assert_eq!(
            fs::read(backup.join("data/nested/note.txt")).unwrap(),
            b"disposable note"
        );
        assert!(backup.join("manifest.json").is_file());
        prepare_data_root(&profile)
            .unwrap()
            .verify_private_tree()
            .unwrap();
        prepare_data_root(&backup)
            .unwrap()
            .verify_private_tree()
            .unwrap();
        let second = migrate_legacy_profile_acl(&profile, &backups).unwrap();
        assert!(second.backup.is_none());
        assert!(backup.exists());
    }

    #[test]
    fn partial_root_repair_is_rerunnable_with_a_new_backup() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, backups) = scratch_profile(scratch.path());
        fs::write(profile.join("note.txt"), b"partial profile").unwrap();
        let root = open_profile_entry(&profile, "", true);
        let child = open_migration_entry(&root, "note.txt", false, false).unwrap();
        make_shared(&child, false, "FR");
        set_private_dacl(&root, &current_user_sid().unwrap(), true).unwrap();
        drop(child);
        drop(root);
        assert!(
            prepare_data_root(&profile)
                .unwrap()
                .verify_private_tree()
                .is_err()
        );
        let result = migrate_legacy_profile_acl(&profile, &backups).unwrap();
        assert!(result.backup.unwrap().join("manifest.json").exists());
        prepare_data_root(&profile)
            .unwrap()
            .verify_private_tree()
            .unwrap();
    }

    #[test]
    fn preflight_refuses_hard_link_and_overlapping_backup() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, backups) = scratch_profile(scratch.path());
        let outside = scratch.path().join("outside.txt");
        fs::write(&outside, b"linked").unwrap();
        fs::hard_link(&outside, profile.join("linked.txt")).unwrap();
        assert!(migrate_legacy_profile_acl(&profile, &backups).is_err());
        assert!(!backups.exists() || fs::read_dir(&backups).unwrap().next().is_none());
        let inside = profile.join("backups");
        assert!(migrate_legacy_profile_acl(&profile, &inside).is_err());
        assert!(!inside.exists());
    }

    #[test]
    fn preflight_refuses_backup_parent_writable_by_everyone() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, _) = scratch_profile(scratch.path());
        let parent = open_profile_entry(scratch.path(), "", true);
        make_shared(&parent, true, "FA");
        drop(parent);
        let unsafe_backup = scratch.path().join("unsafe-backups");
        let error = migrate_legacy_profile_acl(&profile, &unsafe_backup)
            .err()
            .expect("shared backup parent must be rejected");
        assert!(
            error.to_string().contains("backup parent grants"),
            "{error}"
        );
        assert!(!unsafe_backup.exists());
    }

    #[test]
    fn preflight_refuses_unexpected_owner_or_open_writer() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, backups) = scratch_profile(scratch.path());
        let file = open_profile_entry(&profile, "hull.sqlite", false);
        assert!(verify_owner_and_type(&file, "S-1-5-18", false).is_err());
        drop(file);
        let writer = fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(profile.join("hull.sqlite"))
            .unwrap();
        assert!(migrate_legacy_profile_acl(&profile, &backups).is_err());
        drop(writer);
    }

    #[test]
    fn preflight_refuses_reparse_or_extra_stream_when_supported() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, backups) = scratch_profile(scratch.path());
        let target = scratch.path().join("target.txt");
        fs::write(&target, b"target").unwrap();
        let link = profile.join("link.txt");
        if std::os::windows::fs::symlink_file(&target, &link).is_ok() {
            assert!(migrate_legacy_profile_acl(&profile, &backups).is_err());
            fs::remove_file(&link).unwrap();
        }
        let stream = profile.join("hull.sqlite:extra");
        if fs::write(&stream, b"extra stream").is_ok() {
            assert!(migrate_legacy_profile_acl(&profile, &backups).is_err());
        }
    }

    #[test]
    fn held_directory_handle_does_not_block_new_child_creation() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, _) = scratch_profile(scratch.path());
        let held = open_profile_entry(&profile, "", true);
        let create = fs::write(profile.join("late.txt"), b"late child");
        drop(held);
        assert!(
            create.is_ok(),
            "expected a new child to remain possible through its own path"
        );
    }

    #[test]
    fn final_inventory_rejects_a_late_child() {
        let scratch = tempfile::tempdir().unwrap();
        let (profile, _) = scratch_profile(scratch.path());
        let root = open_profile_entry(&profile, "", true);
        let sid = current_user_sid().unwrap();
        let entries = inventory(&root, &sid).unwrap();
        fs::write(profile.join("late.txt"), b"late child").unwrap();
        assert!(verify_inventory_unchanged(&root, &entries, &sid).is_err());
    }
}
