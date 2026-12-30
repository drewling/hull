use super::*;

fn grant_everyone_read(path: &Path, root: &hull_store::DataRootGuard) {
    use std::{
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
        },
        Security::{
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION,
        },
    };

    let directory = root.try_clone_directory().unwrap();
    let mut owner = ptr::null_mut();
    let mut security = ptr::null_mut();
    assert_eq!(
        unsafe {
            GetSecurityInfo(
                directory.as_raw_handle().cast(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut security,
            )
        },
        0
    );
    let mut sid_text = ptr::null_mut();
    assert_ne!(unsafe { ConvertSidToStringSidW(owner, &mut sid_text) }, 0);
    let sid_length = unsafe { (0..).take_while(|index| *sid_text.add(*index) != 0).count() };
    let sid =
        String::from_utf16(unsafe { std::slice::from_raw_parts(sid_text, sid_length) }).unwrap();
    unsafe {
        LocalFree(sid_text.cast());
        LocalFree(security);
    }

    let sddl: Vec<u16> = format!("D:P(A;;FA;;;{sid})(A;;FR;;;WD)")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor = ptr::null_mut();
    assert_ne!(
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        },
        0
    );
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl = ptr::null_mut();
    assert_ne!(
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) },
        0
    );
    assert_ne!(present, 0);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let status = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            ptr::null(),
        )
    };
    unsafe {
        LocalFree(descriptor);
    }
    assert_eq!(status, 0, "{}", io::Error::from_raw_os_error(status as i32));
}

#[test]
fn bound_profile_rejects_a_shared_database_beneath_a_private_root() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("managed");
    let profile = scratch.path().join("profile");
    let working = scratch.path().join("working");
    hull_store::prepare_data_root(&root).unwrap();
    let guard = hull_store::prepare_data_root(&profile).unwrap();
    hull_store::prepare_data_root(&working).unwrap();
    private_database(&profile);
    guard.verify_private().unwrap();
    grant_everyone_read(&profile.join("hull.sqlite"), &guard);
    let error = Transaction::open_for_profile(&root, &profile, &working)
        .err()
        .expect("shared profile descendant must be rejected");
    assert!(error.to_string().contains("unexpected ACEs"), "{error}");
}

#[test]
fn abandoned_stage_is_quarantined_but_pending_update_is_preserved() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("managed");
    hull_store::prepare_data_root(&root).unwrap();
    fs::create_dir(root.join(INSTALLED)).unwrap();
    fs::create_dir(root.join(STAGED)).unwrap();
    fs::write(root.join(STAGED).join("hull-app.exe"), b"old candidate").unwrap();
    let transaction = Transaction::open(&root).unwrap();
    let abandoned = transaction.quarantine_abandoned_stage().unwrap().unwrap();
    assert_eq!(
        fs::read(abandoned.join("hull-app.exe")).unwrap(),
        b"old candidate"
    );
    assert!(!root.join(STAGED).exists());
    fs::create_dir(root.join(STAGED)).unwrap();
    fs::write(root.join(PENDING), b"pending").unwrap();
    assert!(transaction.quarantine_abandoned_stage().is_err());
    assert!(root.join(STAGED).is_dir());
    assert_eq!(fs::read(root.join(PENDING)).unwrap(), b"pending");
}

#[test]
fn rollback_refuses_a_different_profile_and_preserves_the_pending_record() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("managed");
    let original = scratch.path().join("original profile");
    let other = scratch.path().join("other profile");
    let working = scratch.path().join("working folder");
    for dir in [&root, &original, &other, &working] {
        hull_store::prepare_data_root(dir)
            .unwrap()
            .verify_private()
            .unwrap();
    }
    for dir in [&original, &other] {
        private_database(dir);
    }
    fs::create_dir(root.join(INSTALLED)).unwrap();
    fs::write(root.join(INSTALLED).join("hull-app.exe"), b"original").unwrap();
    fs::create_dir(root.join(STAGED)).unwrap();
    fs::write(root.join(STAGED).join("hull-app.exe"), b"candidate").unwrap();

    let transaction = Transaction::open_for_profile(&root, &original, &working).unwrap();
    transaction.begin_with_store().unwrap();
    transaction.retire_installed().unwrap();
    transaction.activate_staged().unwrap();
    drop(transaction);
    let pending = fs::read(root.join(PENDING)).unwrap();
    let other_before = fs::read(other.join("hull.sqlite")).unwrap();
    let wrong = Transaction::open_for_profile(&root, &other, &working).unwrap();
    assert!(
        wrong
            .recover()
            .unwrap_err()
            .to_string()
            .contains("no longer matches its snapshot")
    );
    assert_eq!(fs::read(root.join(PENDING)).unwrap(), pending);
    assert_eq!(fs::read(other.join("hull.sqlite")).unwrap(), other_before);
    drop(wrong);

    let resumed = Transaction::open_for_profile(&root, &original, &working).unwrap();
    assert_eq!(resumed.recover().unwrap(), Recovery::Restored);
    assert_eq!(
        fs::read(root.join(INSTALLED).join("hull-app.exe")).unwrap(),
        b"original"
    );
    assert!(!root.join(PENDING).exists());
}

#[test]
fn bound_locations_cannot_overlap_an_installation_slot() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("managed");
    let installed = root.join(INSTALLED);
    let working = scratch.path().join("outside");
    hull_store::prepare_data_root(&installed).unwrap();
    hull_store::prepare_data_root(&working).unwrap();
    drop(hull_store::Store::open(installed.join("hull.sqlite")).unwrap());
    let err = Transaction::open_for_profile(&root, &installed, &working)
        .err()
        .unwrap();
    assert!(err.to_string().contains("overlap the installation slots"));
}

pub(super) fn private_database(profile: &Path) {
    let dir = hull_store::prepare_data_root(profile)
        .unwrap()
        .try_clone_directory()
        .unwrap();
    for name in ["hull.sqlite", "hull.sqlite.lock"] {
        drop(hull_store::create_private_staging_file(&dir, name).unwrap());
    }
    drop(hull_store::Store::open(profile.join("hull.sqlite")).unwrap());
    for name in ["hull.sqlite-wal", "hull.sqlite-shm"] {
        if !profile.join(name).exists() {
            drop(hull_store::create_private_staging_file(&dir, name).unwrap());
        }
    }
}

#[test]
fn rollback_rechecks_the_destination_before_copying_data() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("profile");
    let guard = hull_store::prepare_data_root(&profile).unwrap();
    private_database(&profile);
    let store = hull_store::update_recovery::UpdateStore::lock(&profile).unwrap();
    let mut digest = None;
    store
        .snapshot("backup.sqlite", |hash| {
            digest = Some(hash);
            Ok(())
        })
        .unwrap();
    let digest = digest.unwrap();
    grant_everyone_read(&profile.join("hull.sqlite"), &guard);
    assert!(
        store
            .restore("backup.sqlite", &digest)
            .unwrap_err()
            .to_string()
            .contains("unexpected ACEs")
    );
}

#[test]
fn published_snapshot_includes_committed_wal_pages_without_sidecars() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("profile #1");
    private_database(&profile);
    let db = rusqlite::Connection::open(profile.join("hull.sqlite")).unwrap();
    db.execute_batch("PRAGMA wal_autocheckpoint=0; CREATE TABLE proof(value TEXT); INSERT INTO proof VALUES ('committed');").unwrap();
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    drop(db);
    assert!(fs::metadata(profile.join("hull.sqlite-wal")).unwrap().len() > 0);
    let store = hull_store::update_recovery::UpdateStore::lock(&profile).unwrap();
    let mut digest = None;
    store
        .snapshot("backup.sqlite", |hash| {
            digest = Some(hash);
            Ok(())
        })
        .unwrap();
    let db = rusqlite::Connection::open(profile.join("hull.sqlite")).unwrap();
    db.execute_batch("DELETE FROM proof").unwrap();
    drop(db);
    store.restore("backup.sqlite", &digest.unwrap()).unwrap();
    let db = rusqlite::Connection::open(profile.join("hull.sqlite")).unwrap();
    let value: String = db
        .query_row("SELECT value FROM proof", [], |row| row.get(0))
        .unwrap();
    assert_eq!(value, "committed");
    assert!(!profile.join("backup.sqlite-wal").exists());
    assert!(!profile.join("backup.sqlite-shm").exists());
}
