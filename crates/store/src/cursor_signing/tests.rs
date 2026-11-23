use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};
use tempfile::tempdir;

fn database_and_signer(directory: &Path) -> (PathBuf, CursorKeyFile) {
    let database = directory.join("hull.sqlite");
    fs::write(&database, b"database").unwrap();
    let signer = CursorKeyFile::open_for_database(&database).unwrap();
    (database, signer)
}

fn key_path(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_os_string();
    path.push(KEY_SUFFIX);
    PathBuf::from(path)
}

#[test]
fn cursor_key_persists_across_signer_reopen_and_is_private() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let mac = signer.sign(b"typed cursor payload").unwrap();
    assert_eq!(mac.len(), 43);

    let restarted = CursorKeyFile::open_for_database(&database).unwrap();
    restarted.verify(b"typed cursor payload", &mac).unwrap();
    let metadata = fs::metadata(key_path(&database)).unwrap();
    assert_eq!(metadata.mode() & 0o777, 0o600);
}

#[test]
fn prior_cursor_macs_match_pre_upgrade_hmac_sha256_vectors() {
    let directory = tempdir().unwrap();
    let database = directory.path().join("hull.sqlite");
    fs::write(&database, b"database").unwrap();
    let path = key_path(&database);
    fs::write(&path, [0x42_u8; KEY_LENGTH]).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let signer = CursorKeyFile::open_for_database(&database).unwrap();
    let payload = b"prior cursor vector v1";
    let task_result_mac = "r9JE3f_0Z-5ZLmOQHO_umO5gc53C8hQGAALLjNa3i2M";
    let work_evidence_mac = "ecgTTIowj_nYl-JIP_A_-QeElHPAWWNeQDme5bSXtWY";

    assert_eq!(signer.sign(payload).unwrap(), task_result_mac);
    signer.verify(payload, task_result_mac).unwrap();
    assert_eq!(
        signer.sign_work_evidence_artifact(payload).unwrap(),
        work_evidence_mac
    );
    signer
        .verify_work_evidence_artifact(payload, work_evidence_mac)
        .unwrap();
}

#[test]
fn task_result_and_work_evidence_cursors_use_distinct_mac_domains() {
    let directory = tempdir().unwrap();
    let (_, signer) = database_and_signer(directory.path());
    let payload = b"same cursor payload";
    let task_result_mac = signer.sign(payload).unwrap();
    let evidence_mac = signer.sign_work_evidence_artifact(payload).unwrap();

    assert_ne!(task_result_mac, evidence_mac);
    assert!(matches!(
        signer.verify_work_evidence_artifact(payload, &task_result_mac),
        Err(StoreError::InvalidCursor)
    ));
    assert!(matches!(
        signer.verify(payload, &evidence_mac),
        Err(StoreError::InvalidCursor)
    ));
}

#[test]
fn missing_key_recreates_signer_and_old_mac_is_rejected() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let old_mac = signer.sign(b"cursor payload").unwrap();
    fs::remove_file(key_path(&database)).unwrap();

    let restarted = CursorKeyFile::open_for_database(&database).unwrap();
    assert!(matches!(
        restarted.verify(b"cursor payload", &old_mac),
        Err(StoreError::InvalidCursor)
    ));
    let new_mac = restarted.sign(b"cursor payload").unwrap();
    restarted.verify(b"cursor payload", &new_mac).unwrap();
}

#[test]
fn concurrent_first_signers_share_one_atomically_installed_key() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let signer = Arc::new(signer);
    let writers = (0..8)
        .map(|_| {
            let signer = Arc::clone(&signer);
            thread::spawn(move || signer.sign(b"same payload").unwrap())
        })
        .collect::<Vec<_>>();
    let tags = writers
        .into_iter()
        .map(|writer| writer.join().unwrap())
        .collect::<Vec<_>>();
    assert!(tags.iter().all(|tag| tag == &tags[0]));
    assert_eq!(
        fs::metadata(key_path(&database)).unwrap().mode() & 0o777,
        0o600
    );
}

#[test]
fn exclusive_install_uses_the_valid_existing_winner() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let expected_mac = signer.sign(b"winner payload").unwrap();
    let competing_key = [0x3d; KEY_LENGTH];
    let (temporary_name, temporary) = signer.create_temporary_file().unwrap();
    let mut temporary = temporary;
    temporary.write_all(&competing_key).unwrap();
    temporary
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
    temporary.sync_all().unwrap();

    signer
        .install_temporary_key(&temporary_name, &temporary, &competing_key, |parent| {
            parent.sync_all()
        })
        .unwrap();
    assert_eq!(signer.sign(b"winner payload").unwrap(), expected_mac);
    assert!(matches!(
        verify_named_file(&signer.directory, &temporary_name, &temporary),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    ));
    assert!(key_path(&database).exists());
}

#[test]
fn exclusive_install_does_not_replace_a_symlink_destination() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let target = directory.path().join("target-bytes");
    let original = b"preserve target bytes";
    fs::write(&target, original).unwrap();
    let path = key_path(&database);
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let competing_key = [0x3e; KEY_LENGTH];
    let (temporary_name, temporary) = signer.create_temporary_file().unwrap();
    let mut temporary = temporary;
    temporary.write_all(&competing_key).unwrap();
    temporary
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
    temporary.sync_all().unwrap();

    assert!(
        signer
            .install_temporary_key(&temporary_name, &temporary, &competing_key, |parent| {
                parent.sync_all()
            })
            .is_err()
    );
    assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(target).unwrap(), original);
}

#[test]
fn read_only_directory_makes_exclusive_rename_fail_without_installing_a_key() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let proposed_key = [0x3f; KEY_LENGTH];
    let (temporary_name, temporary) = signer.create_temporary_file().unwrap();
    let mut temporary = temporary;
    temporary.write_all(&proposed_key).unwrap();
    temporary
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
    temporary.sync_all().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let result =
        signer.install_temporary_key(&temporary_name, &temporary, &proposed_key, |parent| {
            parent.sync_all()
        });
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();

    assert!(result.is_err());
    assert!(!key_path(&database).exists());
    assert_eq!(fs::read(&database).unwrap(), b"database");
}

#[test]
fn directory_sync_failure_does_not_claim_a_new_key_was_installed_durably() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let new_key = [0x4c; KEY_LENGTH];
    let (temporary_name, temporary) = signer.create_temporary_file().unwrap();
    let mut temporary = temporary;
    temporary.write_all(&new_key).unwrap();
    temporary
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
    temporary.sync_all().unwrap();

    assert!(
        signer
            .install_temporary_key(&temporary_name, &temporary, &new_key, |_| {
                Err(io::Error::other("injected directory sync failure"))
            })
            .is_err()
    );
    assert_eq!(fs::read(key_path(&database)).unwrap(), new_key);
    let mac = signer.sign(b"payload after retry").unwrap();
    signer.verify(b"payload after retry", &mac).unwrap();
}

#[test]
fn malformed_key_fails_closed_without_replacing_existing_bytes() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let path = key_path(&database);
    fs::write(&path, b"preserve this malformed file").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    assert!(matches!(
        signer.sign(b"payload"),
        Err(StoreError::CursorSigningUnavailable)
    ));
    assert_eq!(fs::read(path).unwrap(), b"preserve this malformed file");
}

#[test]
fn symlink_key_fails_closed_without_reading_or_replacing_its_target() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let target = directory.path().join("private-target");
    let original = [0x5a; KEY_LENGTH];
    fs::write(&target, original).unwrap();
    let path = key_path(&database);
    std::os::unix::fs::symlink(&target, &path).unwrap();

    assert!(matches!(
        signer.sign(b"payload"),
        Err(StoreError::CursorSigningUnavailable)
    ));
    assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(target).unwrap(), original);
}

#[test]
fn permissive_key_fails_closed_without_replacing_existing_bytes() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let path = key_path(&database);
    let original = [0x6b; KEY_LENGTH];
    fs::write(&path, original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

    assert!(matches!(
        signer.sign(b"payload"),
        Err(StoreError::CursorSigningUnavailable)
    ));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn replacing_the_database_directory_does_not_redirect_key_operations() {
    let directory = tempdir().unwrap();
    let original = directory.path().join("data");
    fs::create_dir(&original).unwrap();
    let database = original.join("hull.sqlite");
    fs::write(&database, b"database").unwrap();
    let signer = CursorKeyFile::open_for_database(&database).unwrap();
    let moved = directory.path().join("data-moved");
    fs::rename(&original, &moved).unwrap();
    fs::create_dir(&original).unwrap();
    let decoy = key_path(&original.join("hull.sqlite"));
    fs::write(&decoy, b"leave this path alone").unwrap();

    signer.sign(b"payload").unwrap();
    assert_eq!(fs::read(decoy).unwrap(), b"leave this path alone");
    assert!(key_path(&moved.join("hull.sqlite")).exists());
}

#[test]
fn read_only_directory_does_not_publish_a_partial_key_on_write_failure() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let result = signer.sign(b"payload");
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();

    assert!(matches!(result, Err(StoreError::CursorSigningUnavailable)));
    assert!(!key_path(&database).exists());
}

#[test]
fn conflicting_key_directory_is_preserved_when_signing_cannot_create_key() {
    let directory = tempdir().unwrap();
    let (database, signer) = database_and_signer(directory.path());
    let path = key_path(&database);
    fs::create_dir(&path).unwrap();

    assert!(matches!(
        signer.sign(b"payload"),
        Err(StoreError::CursorSigningUnavailable)
    ));
    assert!(path.is_dir());
}
