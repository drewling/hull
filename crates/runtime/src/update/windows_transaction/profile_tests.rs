use super::*;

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
        drop(hull_store::Store::open(dir.join("hull.sqlite")).unwrap());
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
